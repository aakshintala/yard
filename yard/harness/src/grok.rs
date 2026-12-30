//! Grok Build as a harness: `grok -p --output-format streaming-json`, one
//! JSON record a line on stdout. Its runs bill the plan `grok` is signed in
//! to. Read from grok 2.0.25 (`docs/design/harness.md`; the recorded streams
//! are in `tests/streams/grok-*`).
//!
//! The prompt goes in on standard input. A lane run passes
//! `--always-approve` (the worktree is the containment, as for a Claude Code
//! job). Every run passes `--no-auto-update` and gets no `XAI_API_KEY`, which
//! would bill the API instead of the plan. A role's activation
//! ([`Spec::startup`]) instead asks grok's own reviewer (`--permission-mode
//! auto`), keeps no memory across sessions, and runs in a home of its own
//! beside its worktree, signed in with the host's login file in place
//! (`docs/design/harness.md`, "What a role needs from its tool"). A fresh run is given its session id with
//! `--session-id`, so a run stopped before its `end` record still has one to
//! resume. A run stopped in its first seconds reports the id too, though
//! grok may not have saved the session yet: resuming it then fails with
//! `No session found`. When an effort is set, every run passes it as
//! `--reasoning-effort`.
//!
//! The records: `text` and `thought` carry pieces of a message, not whole
//! ones; `tool_call` starts a call and `tool_call_update` ends it with the
//! status `completed` or `failed`; `usage` closes a model call; `end` carries
//! the run's usage, session and stop reason; `error` is a run that failed.
//! The result's text is the run's last message.
//!
//! What the stream does not carry:
//! - A message mid-run. Standard input closes once the prompt is written, so
//!   the inbox has no channel and a send is `held`, given in one more turn
//!   (harness.md section 2).
//! - A cost. It is worked out from the usage where a price row exists, and
//!   stays unknown otherwise.
//! - A compaction, or a usage that is one turn's own: the newest turn's
//!   counts stay zero. A run that did not end normally has no usage.

use crate::claude::{NO_RESULT, is_limit};
use crate::process;
use crate::{Clock, Driver, Ended, Event, Handle, Outcome, Spec, Usage};
use serde_json::Value;
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The variable that makes `grok` bill the API instead of its sign-in.
const API_KEY: &str = "XAI_API_KEY";

/// What a role launch turns off: the person's connectors, and what grok reads
/// of other tools' settings and instruction files.
fn role_env(home: &Path, login: &Path) -> Vec<(String, String)> {
    let mut env = vec![
        ("HOME".into(), home.to_string_lossy().into_owned()),
        (
            "GROK_HOME".into(),
            home.join(".grok").to_string_lossy().into_owned(),
        ),
        (
            "GROK_AUTH_PATH".into(),
            login.to_string_lossy().into_owned(),
        ),
        ("GROK_MANAGED_MCPS_ENABLED".into(), "false".into()),
    ];
    for tool in ["CLAUDE", "CURSOR", "CODEX"] {
        for kind in ["SKILLS", "RULES", "AGENTS", "MCPS", "HOOKS", "SESSIONS"] {
            env.push((format!("GROK_{tool}_{kind}_ENABLED"), "false".into()));
        }
    }
    env
}

/// The home of the role whose activations run in `worktree`. It stays from
/// one activation to the next, since a session resumes from it, and it is
/// outside the worktree, so grok reads none of it as project files.
fn role_home(worktree: &Path) -> PathBuf {
    let mut name = worktree.file_name().unwrap_or_default().to_os_string();
    name.push(".grok-home");
    worktree.with_file_name(name)
}

/// What `spec`'s job would have had for `name`.
fn inherited(spec: &Spec, name: &str) -> Option<String> {
    (spec.env.iter().rev())
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.clone())
        .or_else(|| std::env::var(name).ok())
}

/// The environment a role launch adds, with its home made.
fn role_launch(spec: &Spec) -> std::io::Result<Vec<(String, String)>> {
    let home = role_home(&spec.cwd);
    std::fs::create_dir_all(home.join(".grok"))?;
    let login = PathBuf::from(inherited(spec, "HOME").unwrap_or_default()).join(".grok/auth.json");
    Ok(role_env(&home, &login))
}

/// The session a run is started with.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Session<'a> {
    /// A new session under this id.
    Fresh(&'a str),
    /// The session of this id, continued.
    Resume(&'a str),
}

/// Argv for a run, without the program. The prompt is not in it: standard
/// input carries it, since a brief can be longer than one argument may be.
pub(crate) fn argv(
    model: &str,
    effort: Option<&str>,
    session: Session,
    workspace: &Path,
    role: bool,
) -> Vec<String> {
    let permissions: &[&str] = match role {
        true => &["--permission-mode", "auto", "--no-memory"],
        false => &["--always-approve"],
    };
    let mut args: Vec<String> = [
        "--no-auto-update",
        "-p",
        "--output-format",
        "streaming-json",
    ]
    .iter()
    .chain(permissions)
    .chain(&["--model", model, "--cwd"])
    .map(|arg| arg.to_string())
    .collect();
    args.push(workspace.to_string_lossy().into_owned());
    if let Some(effort) = effort {
        args.extend(["--reasoning-effort".into(), effort.into()]);
    }
    let (flag, id) = match session {
        Session::Fresh(id) => ("--session-id", id),
        Session::Resume(id) => ("--resume", id),
    };
    args.extend([flag.into(), id.into()]);
    args
}

/// A tool call the stream showed starting and not yet answering.
#[derive(Debug)]
struct Call {
    id: String,
    name: String,
    input: String,
}

/// Reads a `grok` streaming-json stream, a line at a time.
#[derive(Debug, Default)]
pub struct Parser {
    /// The id the run was started with.
    launched: Option<String>,
    /// The id the stream has been given or has named.
    session: Option<String>,
    /// The pieces of the message now being written.
    message: String,
    /// The last whole message.
    last: String,
    calls: Vec<Call>,
    /// The `usage` of the latest `usage` record.
    usage: Usage,
    end: Option<Value>,
    error: Option<String>,
    saw_stdout: bool,
}

impl Parser {
    /// `session` is the id the run was started with, fresh or resumed.
    pub fn new(session: Option<&str>) -> Self {
        Self {
            launched: session.map(String::from),
            ..Self::default()
        }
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
        let kind = v["type"].as_str();
        // A run that fails to start prints only its error: it made no
        // session.
        if kind != Some("error")
            && self.session.is_none()
            && let Some(id) = v["sessionId"]
                .as_str()
                .map(String::from)
                .or_else(|| self.launched.clone())
        {
            events.push(Event::Session(id.clone()));
            self.session = Some(id);
        }
        match kind {
            Some("text") => self.message.push_str(v["data"].as_str().unwrap_or("")),
            Some("usage") => {
                events.extend(self.close_message());
                self.usage = usage_of(&v["usage"]);
            }
            Some("tool_call") => {
                events.extend(self.close_message());
                self.calls.push(Call {
                    id: v["toolCallId"].as_str().unwrap_or("").to_string(),
                    name: v["toolName"].as_str().unwrap_or("tool").to_string(),
                    input: v["rawInput"].to_string(),
                });
            }
            Some("tool_call_update") => events.extend(self.answer(&v)),
            Some("error") => {
                self.error = v["message"].as_str().map(String::from);
            }
            Some("end") => {
                events.extend(self.close_message());
                if v.get("usage").is_some_and(Value::is_object) {
                    events.push(Event::Usage(usage_of(&v["usage"])));
                }
                if let Some(id) = v["sessionId"].as_str() {
                    self.session = Some(id.to_string());
                }
                self.end = Some(v);
            }
            _ => {}
        }
        events
    }

    fn close_message(&mut self) -> Option<Event> {
        let text = std::mem::take(&mut self.message);
        if text.trim().is_empty() {
            return None;
        }
        self.last = text.clone();
        Some(Event::Said(text))
    }

    /// The call an update ends, if it ends one.
    fn answer(&mut self, v: &Value) -> Option<Event> {
        let status = v["status"].as_str()?;
        if status != "completed" && status != "failed" {
            return None;
        }
        let at = self
            .calls
            .iter()
            .position(|c| v["toolCallId"].as_str() == Some(c.id.as_str()))?;
        let call = self.calls.remove(at);
        let raw = &v["rawOutput"];
        Some(Event::Tool {
            name: call.name,
            input: call.input,
            result: result_of(v),
            // A shell command that exits non-zero is still `completed`.
            failed: status == "failed" || raw["exit_code"].as_i64().is_some_and(|c| c != 0),
            action: None,
        })
    }

    /// The message being written, and the calls the run ended before they
    /// answered, each with an empty result.
    pub fn flush(&mut self) -> Vec<Event> {
        let mut events: Vec<Event> = self.close_message().into_iter().collect();
        events.extend(self.calls.drain(..).map(|c| Event::Tool {
            name: c.name,
            input: c.input,
            result: String::new(),
            failed: false,
            action: None,
        }));
        events
    }

    /// The run's result. `launched` is the session kept when the stream
    /// never showed one: the one the run was to continue, or the id of a run
    /// this layer ended.
    pub fn finish(mut self, clean_exit: bool, stderr: String, launched: Option<&str>) -> Outcome {
        self.close_message();
        let mut out = Outcome {
            clean_exit,
            session_id: self.session.or_else(|| launched.map(String::from)),
            usage: self.usage,
            is_error: Some(true),
            ..Outcome::default()
        };
        let mut stop = None;
        if let Some(end) = &self.end {
            stop = end["stopReason"].as_str();
            if end["usage"].is_object() {
                out.usage = usage_of(&end["usage"]);
            }
            out.model = end["modelUsage"]
                .as_object()
                .and_then(|m| m.keys().next().cloned());
        }
        if stop == Some("end_turn") {
            out.is_error = Some(false);
            out.text = self.last;
            out.stderr = stderr;
            return out;
        }
        let error = match (self.error, stop) {
            (Some(error), _) => error,
            (None, Some(reason)) if reason != "cancelled" => {
                format!("the run ended early: {reason}")
            }
            // A failed start with no stdout: its stderr says why.
            (None, None) if !clean_exit && !self.saw_stdout && !stderr.trim().is_empty() => {
                stderr.trim().to_string()
            }
            _ => NO_RESULT.to_string(),
        };
        out.limit = is_limit(&error) || error.to_lowercase().contains("you're out of usage");
        out.error = Some(error);
        out.stderr = stderr;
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
    fn in_flight(&self) -> crate::InFlight {
        if let Some(call) = self.calls.first() {
            crate::InFlight::ToolCall {
                name: call.name.clone(),
            }
        } else if self.saw_stdout && self.end.is_none() {
            crate::InFlight::ModelRequest { after_tool: None }
        } else {
            crate::InFlight::Neither
        }
    }
    fn flush(&mut self) -> Vec<Event> {
        Parser::flush(self)
    }
}

/// An ended call's text: its content's text items, else the output the model
/// was shown.
fn result_of(v: &Value) -> String {
    let text: String = v["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item.pointer("/content/text").and_then(Value::as_str))
        .collect();
    if !text.is_empty() {
        return text;
    }
    v.pointer("/rawOutput/output_for_prompt")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// A record's counts. The input count leaves out the cached tokens, and the
/// output count includes the reasoning tokens.
fn usage_of(u: &Value) -> Usage {
    let count = |key: &str| u[key].as_u64().unwrap_or(0);
    Usage {
        input: count("input_tokens"),
        output: count("output_tokens"),
        cache_read: count("cache_read_input_tokens"),
        cache_write: count("cache_creation_input_tokens"),
    }
}

pub(crate) fn attempt(
    spec: &Spec,
    handle: &Handle,
    clock: &dyn Clock,
    on: &mut dyn FnMut(&Event),
) -> Outcome {
    let fresh;
    let session = match spec.resume.as_deref() {
        Some(id) => Session::Resume(id),
        None => {
            fresh = process::random_uuid();
            Session::Fresh(&fresh)
        }
    };
    let (Session::Fresh(id) | Session::Resume(id)) = session;
    let mut parser = Parser::new(Some(id));
    let launched = spec.resume.as_deref();
    let role = spec.startup.is_some();
    let added = match role.then(|| role_launch(spec)).transpose() {
        Ok(added) => added.unwrap_or_default(),
        Err(e) => return parser.finish(false, process::spawn_failure(spec, &e), launched),
    };
    let mut command = Command::new(&spec.program);
    crate::env::clean_for_job(Driver::Grok, &mut command);
    let spawned = handle.spawn(
        command
            .args(argv(
                &spec.model,
                spec.effort.as_deref(),
                session,
                &spec.cwd,
                role,
            ))
            .current_dir(&spec.cwd)
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .envs(added)
            .env_remove(API_KEY)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // Its own group, so a stop also ends the commands the model started.
            .process_group(0),
    );
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => return parser.finish(false, process::spawn_failure(spec, &e), launched),
    };
    // A thread, so a prompt larger than the pipe never holds the watchdog.
    // The pipe closes once the prompt is written: grok reads it to its end.
    if let Some(mut stdin) = child.stdin.take() {
        let prompt = spec.one_message();
        std::thread::spawn(move || {
            let _ = stdin.write_all(prompt.as_bytes());
        });
    }
    // No inbox channel: a send is answered `held`.
    let watched = process::watch(child, &mut parser, None, spec, handle, clock, on);
    // A run this layer ended may have saved its session and printed nothing
    // yet: it keeps the id it was started with. A run that failed to start
    // ends on its own, and reports none.
    let kept = match watched.ended {
        Ended::Exited => launched,
        _ => Some(id),
    };
    let mut out = parser.finish(watched.clean, watched.stderr, kept);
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

    #[test]
    fn a_fresh_run_names_its_session_and_a_resume_continues_one() {
        let args = argv(
            "grok-4.7",
            None,
            Session::Fresh("sid"),
            Path::new("/w"),
            false,
        );
        assert_eq!(
            args,
            [
                "--no-auto-update",
                "-p",
                "--output-format",
                "streaming-json",
                "--always-approve",
                "--model",
                "grok-4.7",
                "--cwd",
                "/w",
                "--session-id",
                "sid",
            ]
        );
        let args = argv(
            "grok-4.7",
            None,
            Session::Resume("sid"),
            Path::new("/w"),
            false,
        );
        assert_eq!(args[args.len() - 2..], ["--resume", "sid"]);
        assert!(!args.iter().any(|arg| arg == "--reasoning-effort"));
        for session in [Session::Fresh("sid"), Session::Resume("sid")] {
            let args = argv("grok-4.7", Some("high"), session, Path::new("/w"), false);
            assert_eq!(
                args[args.len() - 4..args.len() - 2],
                ["--reasoning-effort", "high"]
            );
            let flag = match session {
                Session::Fresh(_) => "--session-id",
                Session::Resume(_) => "--resume",
            };
            assert_eq!(args[args.len() - 2..], [flag, "sid"]);
        }
    }

    #[test]
    fn a_role_launch_asks_the_reviewer_and_takes_nothing_of_the_persons() {
        assert_eq!(
            argv(
                "grok-4.7",
                None,
                Session::Fresh("sid"),
                Path::new("/w"),
                true
            ),
            [
                "--no-auto-update",
                "-p",
                "--output-format",
                "streaming-json",
                "--permission-mode",
                "auto",
                "--no-memory",
                "--model",
                "grok-4.7",
                "--cwd",
                "/w",
                "--session-id",
                "sid",
            ]
        );
        let home = role_home(Path::new("/a/.activations/chief"));
        assert_eq!(home, Path::new("/a/.activations/chief.grok-home"));
        let env: Vec<String> = role_env(&home, Path::new("/u/.grok/auth.json"))
            .into_iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        let mut expected = vec![
            "HOME=/a/.activations/chief.grok-home".to_string(),
            "GROK_HOME=/a/.activations/chief.grok-home/.grok".into(),
            "GROK_AUTH_PATH=/u/.grok/auth.json".into(),
            "GROK_MANAGED_MCPS_ENABLED=false".into(),
        ];
        for tool in ["CLAUDE", "CURSOR", "CODEX"] {
            for kind in ["SKILLS", "RULES", "AGENTS", "MCPS", "HOOKS", "SESSIONS"] {
                expected.push(format!("GROK_{tool}_{kind}_ENABLED=false"));
            }
        }
        assert_eq!(env, expected);
    }

    #[test]
    fn a_run_killed_before_its_end_keeps_the_id_it_was_started_with() {
        let mut p = Parser::new(Some("fresh"));
        let events = p.line(r#"{"type":"available_commands"}"#);
        assert_eq!(events, [Event::Session("fresh".into())]);
        p.line(r#"{"type":"text","data":"half"}"#);
        let out = p.finish(false, String::new(), None);
        assert_eq!(out.session_id.as_deref(), Some("fresh"));
        assert_eq!(out.error.as_deref(), Some(NO_RESULT));
        assert_eq!(out.text, "");
    }

    #[test]
    fn a_stop_reason_that_is_not_a_clean_end_is_an_error() {
        let mut p = Parser::new(None);
        p.line(r#"{"type":"end","stopReason":"max_tokens","sessionId":"s"}"#);
        let out = p.finish(true, String::new(), None);
        assert_eq!(out.is_error, Some(true));
        assert_eq!(
            out.error.as_deref(),
            Some("the run ended early: max_tokens")
        );
    }
}
