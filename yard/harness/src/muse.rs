//! Muse's own CLI as a harness: `muse exec --json`, one JSON record a line
//! on stdout. Its runs bill the Muse subscription; a model is configured as
//! `muse/<id>` and run as `<id>`, never as Fiber's metered `fiber/muse/`.
//!
//! The argv and the prompt file are adapted from aakshintala/delegate
//! `src/backends/muse/mod.rs` at commit 9949565f. As there, every run passes
//! `--disable-approval` and `--trust-workspace`, and the sandbox is off: the
//! worktree is the containment, as for a Claude Code job.
//!
//! Three things the stream does not carry:
//! - A message mid-run. `muse exec` refuses a session message
//!   (`target_surface_excluded`), so the inbox has no channel and a send is
//!   `held`, given in one more turn (harness.md section 2).
//! - A compaction. Muse writes it to its own session log only, so the log
//!   is read once the run ends ([`compactions`]).
//! - A version or a cost. The version comes from `muse --version`; the cost
//!   stays unknown unless a price row exists for the model.

use crate::claude::{NO_RESULT, is_limit};
use crate::process::{self, random_uuid};
use crate::{Clock, Event, Handle, Outcome, Spec, Usage};
use serde_json::Value;
use std::collections::HashSet;
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The prefix a configured Muse model carries.
pub(crate) const PREFIX: &str = "muse/";

/// Argv for a run, without the program. `session` is created when it does
/// not exist and continued when it does. The prompt is in the file
/// `prompt_file` names: a brief can be longer than one argument may be.
pub(crate) fn argv(
    model: &str,
    effort: Option<&str>,
    session: &str,
    workspace: &Path,
    prompt_file: &Path,
) -> Vec<String> {
    let mut args: Vec<String> = [
        "exec",
        "--json",
        "--disable-approval",
        "--trust-workspace",
        "--disable-sandbox",
        "--disable-reminders",
        "--model",
        model.strip_prefix(PREFIX).unwrap_or(model),
    ]
    .map(String::from)
    .to_vec();
    if let Some(effort) = effort {
        args.extend(["--reasoning-effort".into(), effort.into()]);
    }
    args.extend([
        "--session-id".into(),
        session.into(),
        "--workspace".into(),
        workspace.to_string_lossy().into_owned(),
        "--prompt-file".into(),
        prompt_file.to_string_lossy().into_owned(),
        "--".into(),
    ]);
    args
}

/// Reads a `muse exec --json` stream, a line at a time.
#[derive(Debug, Default)]
pub struct Parser {
    session: Option<String>,
    run: Option<String>,
    model: Option<String>,
    /// Text deltas not yet given as [`Event::Said`].
    said: String,
    tool_tasks: HashSet<String>,
    running: HashSet<String>,
    usage: Option<Usage>,
    terminal: Option<Value>,
    http_status: Option<u16>,
    saw_stdout: bool,
}

impl Parser {
    pub fn new() -> Self {
        Self::default()
    }

    /// The run's id, which Muse's session log names it by.
    pub fn run_id(&self) -> Option<&str> {
        self.run.as_deref()
    }

    /// Whether a tool call is running.
    pub fn in_tool(&self) -> bool {
        !self.running.is_empty()
    }

    pub fn line(&mut self, line: &str) -> Vec<Event> {
        self.saw_stdout = true;
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            return Vec::new();
        };
        let mut events = Vec::new();
        if self.session.is_none()
            && v.pointer("/stream/kind").and_then(Value::as_str) == Some("session")
            && let Some(id) = v.pointer("/stream/id").and_then(Value::as_str)
        {
            self.session = Some(id.to_string());
            events.push(Event::Session(id.to_string()));
        }
        let p = &v["payload"];
        if self.run.is_none()
            && let Some(id) = p.pointer("/run_stream/id").and_then(Value::as_str)
        {
            self.run = Some(id.to_string());
        }
        let task = || p["task_id"].as_str().unwrap_or("").to_string();
        match v["payload_type"].as_str().unwrap_or("") {
            "run.model.configured" => self.model = p["model_id"].as_str().map(String::from),
            "run.output.delta" => self.said.push_str(p["text"].as_str().unwrap_or("")),
            "task.lifecycle.proposed" => {
                let kind = p.pointer("/event/task_kind").and_then(Value::as_str);
                if kind.is_some_and(|k| k.starts_with("tool.")) {
                    self.tool_tasks.insert(task());
                }
            }
            "task.lifecycle.started" if self.tool_tasks.contains(&task()) => {
                events.extend(self.flush());
                self.running.insert(task());
            }
            "task.lifecycle.completed" | "task.lifecycle.failed" | "task.lifecycle.cancelled" => {
                self.running.remove(&task());
            }
            "task.lifecycle.status" => {
                let facets = p.pointer("/event/details/facets").and_then(Value::as_array);
                if let Some(status) = facets
                    .into_iter()
                    .flatten()
                    .find_map(|f| f["http_status"].as_u64())
                {
                    self.http_status = u16::try_from(status).ok();
                }
            }
            "tool.result" => {
                events.extend(self.flush());
                let facts = &p["correlation_facts"];
                let result = p["text"].as_str().unwrap_or("").to_string();
                events.push(Event::Tool {
                    name: facts["tool_name"].as_str().unwrap_or("tool").to_string(),
                    input: input_of(&result),
                    result,
                    failed: facts["outcome"].as_str() != Some("success"),
                    action: None,
                });
            }
            "run.usage" => {
                let usage = usage_of(p);
                self.usage = Some(usage);
                events.push(Event::Usage(usage));
            }
            t if t.starts_with("run.terminal.") => {
                events.extend(self.flush());
                self.terminal = Some(p.clone());
            }
            _ => {}
        }
        events
    }

    /// The text not yet given.
    pub fn flush(&mut self) -> Vec<Event> {
        if self.said.trim().is_empty() {
            self.said.clear();
            return Vec::new();
        }
        vec![Event::Said(std::mem::take(&mut self.said))]
    }

    pub fn finish(self, clean_exit: bool, stderr: String, launched: Option<&str>) -> Outcome {
        let mut out = Outcome {
            session_id: self.session.or_else(|| launched.map(String::from)),
            model: self.model,
            usage: self.usage.unwrap_or_default(),
            clean_exit,
            ..Outcome::default()
        };
        let Some(t) = self.terminal else {
            // A failed start with no stdout: its stderr says why.
            out.error = Some(
                if !clean_exit && !self.saw_stdout && !stderr.trim().is_empty() {
                    stderr.trim().to_string()
                } else {
                    NO_RESULT.to_string()
                },
            );
            out.is_error = Some(true);
            out.stderr = stderr;
            return out;
        };
        out.stderr = stderr;
        let text = t["text"].as_str().unwrap_or("").to_string();
        if t["terminal"].as_str() == Some("completed") {
            out.is_error = Some(false);
            out.text = text;
            return out;
        }
        let error = [t["reason"].as_str().unwrap_or(""), &text]
            .into_iter()
            .find(|s| !s.trim().is_empty())
            .unwrap_or("the harness reported an error")
            .to_string();
        out.is_error = Some(true);
        out.api_error_status = self.http_status;
        out.limit = self.http_status == Some(429) || is_limit(&error) || is_muse_limit(&error);
        out.error = Some(error);
        out
    }
}

/// Muse's own wording of a limit, from a limit its session log recorded:
/// "API error 429 [request_id=..]: Subscription quota exhausted. Your usage
/// window resets at .. (rate_limit_error)". `is_limit` matches none of it.
fn is_muse_limit(text: &str) -> bool {
    let t = text.to_lowercase();
    t.contains("quota exhausted") || t.contains("rate_limit_error")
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

/// A tool call's input. The stream gives none of its own: a shell call's
/// result carries its `command`, which is the input a session reader needs.
/// Any other result gives an empty input.
fn input_of(result: &str) -> String {
    serde_json::from_str::<Value>(result)
        .ok()
        .and_then(|v| v["command"].as_str().map(String::from))
        .map(|command| serde_json::json!({ "command": command }).to_string())
        .unwrap_or_default()
}

/// A `run.usage` record's counts, summed over its models. Muse's input
/// count includes the cached tokens.
fn usage_of(p: &Value) -> Usage {
    let mut usage = Usage::default();
    for m in p["models"].as_array().into_iter().flatten() {
        let count = |k: &str| m[k].as_u64().unwrap_or(0);
        let cached = count("cached_tokens");
        usage.add(&Usage {
            input: count("input_tokens").saturating_sub(cached),
            output: count("output_tokens"),
            cache_read: cached,
            cache_write: 0,
        });
    }
    usage
}

/// The compactions Muse's session log records for the run `run`, each with
/// the prompt's estimated size before and after.
pub fn compactions(log: impl BufRead, run: &str) -> Vec<Event> {
    const KIND: &str = "context_compaction_installed";
    log.lines()
        .map_while(Result::ok)
        .filter(|line| line.contains(KIND))
        .filter_map(|line| serde_json::from_str::<Value>(&line).ok())
        .filter(|v| {
            v.pointer("/payload/run_id").and_then(Value::as_str) == Some(run)
                && v.pointer("/payload/event/kind").and_then(Value::as_str) == Some(KIND)
        })
        .map(|v| {
            let tokens = |at: &str| {
                v.pointer(&format!("/payload/event/{at}/estimated_prompt_tokens"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
            };
            Event::Compacted {
                before: tokens("budget_before"),
                after: tokens("budget_after"),
            }
        })
        .collect()
}

/// Where Muse keeps a session's log under its data directory `root`:
/// `sessions/<year>/<month>/<day>/<session>/session.jsonl`, dated by the
/// session's start.
pub(crate) fn session_log(root: &Path, session: &str) -> Option<PathBuf> {
    let dirs = |p: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(p)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect()
    };
    let mut days = vec![root.join("sessions")];
    for _ in 0..3 {
        days = days.iter().flat_map(|d| dirs(d)).collect();
    }
    days.into_iter()
        .map(|day| day.join(session).join("session.jsonl"))
        .find(|log| log.is_file())
}

/// Muse's data directory: `$XDG_DATA_HOME/muse`, else
/// `~/.local/share/muse`. The job's environment wins over yard's own.
fn data_dir(env: &[(String, String)]) -> Option<PathBuf> {
    let var = |k: &str| {
        env.iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.clone())
            .or_else(|| std::env::var(k).ok())
            .filter(|v| !v.is_empty())
    };
    var("XDG_DATA_HOME")
        .map(|d| PathBuf::from(d).join("muse"))
        .or_else(|| var("HOME").map(|h| PathBuf::from(h).join(".local/share/muse")))
}

/// The version number in `muse --version`'s line, e.g. `1.4.28` from
/// `Muse Code 1.4.28 (1.4.28-R10562.1)`.
pub(crate) fn version_number(line: &str) -> Option<String> {
    line.split_whitespace()
        .find(|w| w.starts_with(|c: char| c.is_ascii_digit()))
        .map(String::from)
}

/// The prompt, in a file only its owner reads, removed when dropped.
struct PromptFile(PathBuf);

impl PromptFile {
    fn create(prompt: &str) -> std::io::Result<Self> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let path = std::env::temp_dir().join(format!("yard-muse-prompt-{}", random_uuid()));
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        let file = PromptFile(path);
        f.write_all(prompt.as_bytes())?;
        Ok(file)
    }
}

impl Drop for PromptFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub(crate) fn attempt(
    spec: &Spec,
    handle: &Handle,
    clock: &dyn Clock,
    on: &mut dyn FnMut(&Event),
) -> Outcome {
    let session = spec.resume.clone().unwrap_or_else(random_uuid);
    let parser = Parser::new();
    // A run that never started may not have made the session.
    let failed = |parser: Parser, why: String| {
        let mut out = parser.finish(false, why, None);
        out.session_id = spec.resume.clone();
        out
    };
    let prompt = match PromptFile::create(&spec.one_message()) {
        Ok(p) => p,
        Err(e) => return failed(parser, format!("prompt file: {e}")),
    };
    let spawned = handle.spawn(
        Command::new(&spec.program)
            .args(argv(
                &spec.model,
                spec.effort.as_deref(),
                &session,
                &spec.cwd,
                &prompt.0,
            ))
            .current_dir(&spec.cwd)
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // Its own group, so a stop also ends the commands the model started.
            .process_group(0),
    );
    let child = match spawned {
        Ok(c) => c,
        Err(e) => return failed(parser, format!("{}: {e}", spec.program)),
    };
    let mut parser = parser;
    // No inbox channel: a send is answered `held`.
    let watched = process::watch(child, &mut parser, None, spec, handle, clock, on);
    drop(prompt);
    if let Some(run) = parser.run_id()
        && let Some(log) = data_dir(&spec.env).and_then(|d| session_log(&d, &session))
        && let Ok(file) = std::fs::File::open(log)
    {
        for ev in compactions(BufReader::new(file), run) {
            on(&ev);
        }
    }
    let mut out = parser.finish(watched.clean, watched.stderr, Some(&session));
    out.ended = watched.ended;
    out.exit_code = watched.code;
    out.version = crate::version(spec.driver, &spec.program)
        .ok()
        .and_then(|line| version_number(&line));
    out
}

#[cfg(test)]
#[path = "../../src/testing/hermetic.rs"]
pub(crate) mod hermetic;

#[cfg(test)]
mod tests {
    use super::{hermetic, *};

    #[test]
    fn a_muse_model_runs_by_its_own_id_and_never_through_fiber() {
        let args = argv(
            "muse/muse-spark-1.3",
            Some("high"),
            "s1",
            Path::new("/w"),
            Path::new("/p"),
        );
        let at = |flag: &str| {
            let i = args.iter().position(|a| a == flag).unwrap();
            args[i + 1].as_str()
        };
        assert_eq!(at("--model"), "muse-spark-1.3");
        assert_eq!(at("--reasoning-effort"), "high");
        assert_eq!(at("--session-id"), "s1");
        assert_eq!(at("--prompt-file"), "/p");
        assert_eq!(args[0], "exec");
        assert_eq!(args.last().map(String::as_str), Some("--"));
        assert!(args.iter().all(|a| !a.contains("fiber/")));
        let plain = argv(
            "muse-spark-1.3",
            None,
            "s1",
            Path::new("/w"),
            Path::new("/p"),
        );
        assert!(!plain.contains(&"--reasoning-effort".to_string()));
    }

    #[test]
    fn a_shell_result_gives_its_command_as_the_input() {
        let line = serde_json::json!({
            "payload_type": "tool.result",
            "payload": {
                "correlation_facts": {"tool_name": "bash", "outcome": "success"},
                "text": "{\"command\": \"echo hi\", \"exit_code\": 0}",
            }
        })
        .to_string();
        let events = Parser::new().line(&line);
        let [Event::Tool { input, .. }] = events.as_slice() else {
            panic!("{events:?}");
        };
        assert_eq!(input, r#"{"command":"echo hi"}"#);
        assert_eq!(input_of("plain text"), "");
    }

    #[test]
    fn the_version_number_is_read_from_the_version_line() {
        assert_eq!(
            version_number("Muse Code 1.4.28 (1.4.28-R10562.1)").as_deref(),
            Some("1.4.28")
        );
        assert_eq!(version_number("Muse Code"), None);
    }

    #[test]
    fn the_prompt_file_is_private_and_removed() {
        use std::os::unix::fs::PermissionsExt;
        let file = PromptFile::create("brief").unwrap();
        let path = file.0.clone();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "brief");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        drop(file);
        assert!(!path.exists());
    }

    #[test]
    fn a_session_log_is_found_under_its_start_date() {
        let root = hermetic::temp_path("muse-session-log");
        let dir = root.join("sessions/2026/12/12/s1");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("session.jsonl"), "").unwrap();
        assert_eq!(session_log(&root, "s1"), Some(dir.join("session.jsonl")));
        assert_eq!(session_log(&root, "s2"), None);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
