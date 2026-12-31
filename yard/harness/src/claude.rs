//! Claude Code: its argv and its stream.
//!
//! `argv` is copied from aakshintala/delegate `src/backends/claude/mod.rs`,
//! and `Parser` is adapted from its `src/stream.rs` (`parse_line`) and the
//! `finish` of `src/backends/cursor/mod.rs`, at commit
//! d49f502d038d0eb01c0abac6388e2f7387591f8e. Added here: per-turn usage,
//! the reported version and model, compactions, this run's own cost and the
//! reading of a limit or a provider's error status.

use crate::{Event, Outcome, Usage};
use serde_json::Value;

/// What a run ends with when the stream had no result line.
pub const NO_RESULT: &str = "no result line";

/// Argv for a run, without the program. Every job runs with writes enabled:
/// `--permission-mode auto`. A fresh run gets the id `session` names. The
/// prompt is not in it: standard input carries it, and each later message,
/// as stream-json lines ([`prompt_lines`], [`user_line`]), and the harness replays each one in
/// its stream when the model is given it.
pub(crate) fn argv(model: &str, effort: Option<&str>, session: Session<'_>) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
        "--input-format",
        "stream-json",
        "--replay-user-messages",
        "--output-format",
        "stream-json",
        "--verbose",
        "--model",
        model,
        "--permission-mode",
        "auto",
    ]
    .map(String::from)
    .to_vec();
    if let Some(effort) = effort {
        args.extend(["--effort".into(), effort.into()]);
    }
    match session {
        Session::Fresh(id) => args.extend(["--session-id".into(), id.into()]),
        Session::Resume(id) => args.extend(["--resume".into(), id.into()]),
    }
    args
}

/// The variable Claude Code reads the context size it compacts a session at
/// from.
pub(crate) const COMPACT_WINDOW_VAR: &str = "CLAUDE_CODE_AUTO_COMPACT_WINDOW";

/// The arguments that make Claude Code keep a session's file `days` days:
/// its `cleanupPeriodDays` setting, given for this run only.
pub(crate) fn keep_args(days: u64) -> Vec<String> {
    vec![
        "--settings".into(),
        format!("{{\"cleanupPeriodDays\":{days}}}"),
    ]
}

/// Role capabilities of the existing stripped Claude Code launch.
pub(crate) const ROLE_CAPABILITIES: crate::RoleCapabilities = crate::RoleCapabilities {
    reviewer: true,
    compaction: crate::Compaction::Hooks,
    resume_by_id: true,
    clean_start: true,
    environment: true,
    system_text: true,
    rules: true,
    hooks: true,
};

/// The arguments an activation is started with ([`crate::Startup`]): no
/// skills listing (`--disable-slash-commands`), no MCP server but those
/// `--mcp-config` names (`--strict-mcp-config`), the fixed part of its
/// brief appended to the system prompt, where Claude Code puts a cache
/// breakpoint, so the next session on the account reads it from cache, and
/// its settings file (`--settings`), which holds the owner's auto-mode rules.
pub(crate) fn startup_args(startup: &crate::Startup) -> Vec<String> {
    let mut args = vec![
        "--disable-slash-commands".to_string(),
        "--strict-mcp-config".to_string(),
    ];
    if let Some(tools) = &startup.tools {
        args.extend(["--tools".into(), tools.join(",")]);
    }
    if let Some(file) = &startup.system_file {
        args.push("--append-system-prompt-file".into());
        args.push(file.to_string_lossy().into_owned());
    }
    if let Some(file) = &startup.settings_file {
        args.push("--settings".into());
        args.push(file.to_string_lossy().into_owned());
    }
    if startup.one_shot {
        args.extend(["--max-turns", "1", "--no-session-persistence"].map(String::from));
    }
    args
}

/// The environment an activation is started with ([`crate::Startup`]): no
/// `CLAUDE.md` file, the user's own included, and no claude.ai connector.
pub(crate) const STARTUP_ENV: [(&str, &str); 3] = [
    ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1"),
    ("CLAUDE_CODE_DISABLE_CLAUDE_MDS", "1"),
    ("ENABLE_CLAUDEAI_MCP_SERVERS", "false"),
];

/// The directory Claude Code keeps the session files of the sessions run in
/// `cwd` in: `projects/<cwd>` under its config directory
/// (`$CLAUDE_CONFIG_DIR`, else `$HOME/.claude`), each character of the path
/// that is not an ASCII letter or digit written as `-`. `var` reads the
/// environment. `None` with neither variable set.
pub fn sessions_dir(
    cwd: &std::path::Path,
    var: &dyn Fn(&str) -> Option<String>,
) -> Option<std::path::PathBuf> {
    let config = match var("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()) {
        Some(dir) => std::path::PathBuf::from(dir),
        None => {
            std::path::PathBuf::from(var("HOME").filter(|home| !home.is_empty())?).join(".claude")
        }
    };
    let name: String = cwd
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    Some(config.join("projects").join(name))
}

/// One user message as a line of the harness's stream-json input.
pub(crate) fn user_line(text: &str) -> String {
    let line = serde_json::json!({
        "type": "user",
        "message": {"role": "user", "content": [{"type": "text", "text": text}]},
    });
    format!("{line}\n")
}

/// A run's first input: `prompt`, then each of the owner's messages, a user
/// message each. All but the last say `shouldQuery: false`, so Claude Code
/// adds them to the session without asking the model, and the model first
/// answers with every one before it. Without that the model answers `prompt`
/// alone before the owner's messages are read.
pub(crate) fn prompt_lines(prompt: &str, owner_messages: &[String]) -> String {
    let mut lines = String::new();
    let mut last = prompt;
    for message in owner_messages {
        let line = serde_json::json!({
            "type": "user",
            "shouldQuery": false,
            "message": {"role": "user", "content": [{"type": "text", "text": last}]},
        });
        lines.push_str(&format!("{line}\n"));
        last = message;
    }
    lines.push_str(&user_line(last));
    lines
}

/// The session a run starts or continues.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Session<'a> {
    Fresh(&'a str),
    Resume(&'a str),
}

/// Reads one run's stream, line by line.
#[derive(Debug, Default)]
pub struct Parser {
    resumed: bool,
    session: Option<String>,
    version: Option<String>,
    model: Option<String>,
    /// Tool calls the model made that have no result yet.
    tools: u32,
    /// Each turn's message id and its latest usage. The stream repeats a
    /// message with a growing output count.
    turns: Vec<(String, Usage)>,
    /// The first assistant response has been observed, even if it lacked usage.
    first_response: bool,
    /// The stream has started a turn and has not shown its result yet.
    turn_running: bool,
    /// The last turn's result line.
    result: Option<Value>,
    /// The usage of every result line, summed: each covers its own turn.
    result_usage: Option<Usage>,
    /// Each result line's own cost; None once one gave none.
    since_cost: Option<f64>,
    results: u32,
    /// Messages sent without asking the model whose result line is still to
    /// come ([`prompt_lines`]).
    unasked: usize,
    /// The run's first input, one text per message, that the stream has not
    /// replayed yet: the session was not seen to take these.
    unread: Vec<String>,
    /// How many of the first input's messages are the owner's.
    owner_messages: usize,
    /// User messages the stream replayed since last taken: the model was
    /// given them.
    given: Vec<String>,
    /// A result line arrived since last taken: a turn ended.
    turn_end: bool,
    saw_stdout: bool,
    /// Tool calls with no result yet: id, name and input.
    calls: Vec<(String, String, String)>,
    /// The tool calls and text blocks already given as events, so a
    /// repeat of a message gives none twice.
    emitted: std::collections::HashSet<String>,
}

impl Parser {
    /// `resumed` is true when the run continues an earlier session: the
    /// harness's total cost then covers the earlier runs too.
    pub fn new(resumed: bool) -> Self {
        Self {
            resumed,
            ..Self::default()
        }
    }

    /// Expect the run's first input ([`prompt_lines`]). Claude Code replays
    /// each message as it adds it to the session, and writes a result line
    /// for each sent without asking the model, which ends no turn.
    pub(crate) fn opening(mut self, prompt: &str, owner_messages: &[String]) -> Self {
        self.unasked = owner_messages.len();
        self.owner_messages = owner_messages.len();
        self.unread = vec![prompt.to_string()];
        self.unread.extend_from_slice(owner_messages);
        self
    }

    /// The session took a user message. It takes them in the order they were
    /// written, so it holds every one before this too. Space at the end is
    /// not compared: Claude Code can add a newline to a message it joins
    /// with the next.
    fn took(&mut self, text: String) {
        let same = |m: &String| m.trim_end() == text.trim_end();
        if let Some(at) = self.unread.iter().position(same) {
            self.unread.drain(..=at);
        }
        self.given.push(text);
    }

    /// True while a tool call the model made has no result: the tool idle
    /// window applies. A result ends it, so a model that stalls after one is
    /// held to the plain idle window.
    pub(crate) fn in_tool(&self) -> bool {
        self.tools > 0
    }

    pub fn in_flight(&self) -> crate::InFlight {
        if let Some((_, name, _)) = self.calls.first() {
            crate::InFlight::ToolCall { name: name.clone() }
        } else if self.turn_running {
            crate::InFlight::ModelRequest { after_tool: None }
        } else {
            crate::InFlight::Neither
        }
    }

    /// The texts of the user messages replayed since the last call.
    pub(crate) fn take_given(&mut self) -> Vec<String> {
        std::mem::take(&mut self.given)
    }

    /// Whether a turn ended since the last call.
    pub(crate) fn take_turn_end(&mut self) -> bool {
        std::mem::take(&mut self.turn_end)
    }

    /// Whether the last turn ended on a provider error the run resumes from
    /// (see [`crate::retryable`]): the run goes on in a further attempt.
    pub(crate) fn may_resume(&self) -> bool {
        self.result
            .as_ref()
            .and_then(|r| r.get("api_error_status").and_then(Value::as_u64))
            .is_some_and(|s| s == 401 || (500..600).contains(&s))
    }

    /// Parse one stdout line into the events it shows.
    pub fn line(&mut self, line: &str) -> Vec<Event> {
        let mut events = Vec::new();
        let line = line.trim();
        if line.is_empty() {
            return events;
        }
        self.saw_stdout = true;
        let Ok(ev) = serde_json::from_str::<Value>(line) else {
            return events;
        };
        if self.session.is_none()
            && let Some(id) = ev.get("session_id").and_then(Value::as_str)
        {
            self.session = Some(id.to_string());
            events.push(Event::Session(id.to_string()));
        }
        match (str_at(&ev, "/type"), str_at(&ev, "/subtype")) {
            (Some("system"), Some("init")) => {
                self.turn_running = true;
                self.version = str_at(&ev, "/claude_code_version").map(String::from);
                self.model = str_at(&ev, "/model").map(String::from);
            }
            (Some("system"), Some("compact_boundary")) => events.push(Event::Compacted {
                before: u64_at(&ev, "/compact_metadata/pre_tokens"),
                after: u64_at(&ev, "/compact_metadata/post_tokens"),
            }),
            (Some("assistant"), _) => {
                self.turn_running = true;
                if !self.first_response
                    && ev.get("is_api_error_message").and_then(Value::as_bool) != Some(true)
                    && str_at(&ev, "/message/model") != Some("<synthetic>")
                {
                    self.first_response = true;
                    let usage = ev.pointer("/message/usage");
                    events.push(Event::Call1Usage {
                        input: usage
                            .and_then(|u| u.get("input_tokens"))
                            .and_then(Value::as_u64),
                        cache_read: usage
                            .and_then(|u| u.get("cache_read_input_tokens"))
                            .and_then(Value::as_u64),
                        cache_write: usage
                            .and_then(|u| u.get("cache_creation_input_tokens"))
                            .and_then(Value::as_u64),
                    });
                }
                for item in ev
                    .pointer("/message/content")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let message = str_at(&ev, "/message/id").unwrap_or_default();
                    match str_at(item, "/type") {
                        Some("tool_use") => {
                            self.tools += 1;
                            let id = str_at(item, "/id").unwrap_or_default().to_string();
                            if self.emitted.insert(format!("tool\0{id}")) {
                                let name = str_at(item, "/name").unwrap_or_default().to_string();
                                let input =
                                    item.get("input").map(Value::to_string).unwrap_or_default();
                                self.calls.push((id, name, input));
                            }
                        }
                        Some("text") => {
                            self.tools = 0;
                            let text = str_at(item, "/text").unwrap_or_default();
                            if !text.is_empty()
                                && self.emitted.insert(format!("text\0{message}\0{text}"))
                            {
                                events.push(Event::Said(text.to_string()));
                            }
                        }
                        _ => {}
                    }
                }
                if let (Some(id), Some(usage)) = (
                    str_at(&ev, "/message/id"),
                    ev.pointer("/message/usage").map(usage_of),
                ) {
                    match self.turns.iter_mut().find(|(t, _)| t == id) {
                        Some((_, seen)) => {
                            // A repeat of the message with more counted:
                            // the growth is the event, so the events sum to
                            // the final count.
                            let latest = seen.most(&usage);
                            let grew = latest.minus(seen);
                            *seen = latest;
                            if grew != Usage::default() {
                                events.push(Event::Usage(grew));
                            }
                        }
                        None => {
                            self.turns.push((id.to_string(), usage));
                            events.push(Event::Usage(usage));
                        }
                    }
                }
            }
            (Some("user"), _) => {
                let replay = ev.get("isReplay").and_then(Value::as_bool) == Some(true);
                if replay && ev.get("shouldQuery").and_then(Value::as_bool) != Some(false) {
                    self.turn_running = true;
                }
                if replay && let Some(text) = str_at(&ev, "/message/content") {
                    self.took(text.to_string());
                }
                for item in ev
                    .pointer("/message/content")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    match str_at(item, "/type") {
                        Some("tool_result") => {
                            self.tools = self.tools.saturating_sub(1);
                            let id = str_at(item, "/tool_use_id").unwrap_or_default();
                            if let Some(at) = self.calls.iter().position(|(call, _, _)| call == id)
                            {
                                let (_, name, input) = self.calls.remove(at);
                                events.push(Event::Tool {
                                    name,
                                    input,
                                    result: result_text(item.get("content")),
                                    failed: item.get("is_error").and_then(Value::as_bool)
                                        == Some(true),
                                    action: None,
                                });
                            }
                        }
                        Some("text") if replay => {
                            self.took(str_at(item, "/text").unwrap_or_default().to_string());
                        }
                        _ => {}
                    }
                }
            }
            // An unasked message's: no turn ran. A version that asked the
            // model anyway counts a turn, and its result is read as one.
            (Some("result"), _)
                if self.unasked > 0
                    && ev.get("num_turns").and_then(Value::as_u64) == Some(0)
                    && ev.get("is_error").and_then(Value::as_bool) == Some(false) =>
            {
                self.unasked -= 1;
            }
            (Some("result"), _) => {
                if let Some(u) = ev.get("usage").filter(|u| u.is_object()) {
                    self.result_usage.get_or_insert_default().add(&usage_of(u));
                }
                let first = self.results == 0;
                self.since_cost = since_last_cost(&ev).and_then(|c| {
                    if first {
                        Some(c)
                    } else {
                        self.since_cost.map(|s| s + c)
                    }
                });
                self.results += 1;
                self.turn_end = true;
                self.turn_running = false;
                self.result = Some(ev);
            }
            _ => {}
        }
        events
    }

    /// The tool calls the run ended before they were answered, each as a
    /// [`Event::Tool`] with an empty result.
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

    /// The run's result. `launched` is the id the run was started with,
    /// kept when the stream never showed one.
    pub fn finish(self, clean_exit: bool, stderr: String, launched: Option<&str>) -> Outcome {
        let turns = self.turns.iter().fold(Usage::default(), |mut sum, (_, u)| {
            sum.add(u);
            sum
        });
        let mut out = Outcome {
            session_id: self.session.or_else(|| launched.map(String::from)),
            version: self.version,
            model: self.model,
            usage: turns,
            last_turn: self
                .turns
                .last()
                .map(|(_, usage)| *usage)
                .unwrap_or_default(),
            clean_exit,
            // The prompt comes first, so what is left past it is the owner's.
            owner_unread: self.unread.len().min(self.owner_messages),
            ..Outcome::default()
        };
        let Some(r) = self.result else {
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
        out.is_error = r.get("is_error").and_then(Value::as_bool);
        let text = str_at(&r, "/result").unwrap_or_default().to_string();
        // Each result line's usage is its own turn's, on a resumed session
        // too, and a run that read a message after a result has more than
        // one; the turns seen are the fallback.
        if let Some(u) = self.result_usage {
            out.usage = u;
        }
        out.cost_usd = self.since_cost.or_else(|| {
            // `total_cost_usd` covers every turn of the session, so only a
            // fresh session's is this run's own.
            (!self.resumed)
                .then(|| r.get("total_cost_usd").and_then(Value::as_f64))
                .flatten()
        });
        out.api_error_status = r
            .get("api_error_status")
            .and_then(Value::as_u64)
            .and_then(|s| u16::try_from(s).ok());
        if out.is_error == Some(true) {
            out.limit = is_limit(&text);
            out.error = Some(if text.is_empty() {
                "the harness reported an error".to_string()
            } else {
                text
            });
        } else {
            out.text = text;
        }
        out
    }
}

/// A result line's own cost: the per-model costs since the last result.
fn since_last_cost(r: &Value) -> Option<f64> {
    r.get("model_usage_since_last_result")
        .and_then(Value::as_object)
        .filter(|m| !m.is_empty())?
        .values()
        .map(|m| m.get("costUSD").and_then(Value::as_f64))
        .sum()
}

/// Whether an error's text is the harness saying a usage limit was hit.
pub fn is_limit(text: &str) -> bool {
    let t = text.to_lowercase();
    [
        "hit your limit",
        "usage limit",
        "limit reached",
        "rate limit",
    ]
    .iter()
    .any(|p| t.contains(p))
}

/// A tool result's text: a string as it is, or the text items of a list,
/// one per line. An item that is not text, such as an image, is named.
pub(crate) fn result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match str_at(item, "/type") {
                Some("text") => str_at(item, "/text").unwrap_or_default().to_string(),
                Some(other) => format!("[{other}]"),
                None => String::new(),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn usage_of(u: &Value) -> Usage {
    Usage {
        input: u64_at(u, "/input_tokens"),
        output: u64_at(u, "/output_tokens"),
        cache_read: u64_at(u, "/cache_read_input_tokens"),
        cache_write: u64_at(u, "/cache_creation_input_tokens"),
    }
}

fn str_at<'a>(v: &'a Value, ptr: &str) -> Option<&'a str> {
    v.pointer(ptr).and_then(Value::as_str)
}

fn u64_at(v: &Value, ptr: &str) -> u64 {
    v.pointer(ptr).and_then(Value::as_u64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A result line that counts a turn is the model's, even while an
    /// unasked message's is expected: a version that asked the model anyway
    /// still ends its turn.
    #[test]
    fn only_a_result_of_no_turn_is_taken_for_an_unasked_message() {
        let result = |turns: u32, text: &str| {
            format!(
                r#"{{"type":"result","is_error":false,"num_turns":{turns},"result":"{text}","session_id":"s"}}"#
            )
        };
        let mut p = Parser::new(false).opening("yard", &["owner".into()]);
        p.line(&result(0, ""));
        assert!(!p.take_turn_end());
        p.line(&result(0, ""));
        assert!(p.take_turn_end(), "only one was expected");

        let mut p = Parser::new(false).opening("yard", &["owner".into()]);
        p.line(&result(1, "asked"));
        assert!(p.take_turn_end());
        assert_eq!(p.finish(true, String::new(), None).text, "asked");
    }

    /// A replayed message was taken, and so was each before it. One Claude
    /// Code ended with a newline of its own is still known.
    #[test]
    fn an_owner_message_not_replayed_is_unread() {
        let owner = ["Yes.".to_string(), "Yes.".into(), "Not on Friday.".into()];
        let unread = |replayed: &[&str]| {
            let mut p = Parser::new(false).opening("yard", &owner);
            for text in replayed {
                let content = serde_json::json!([{"type": "text", "text": text}]);
                let line = serde_json::json!({
                    "type": "user", "isReplay": true, "message": {"content": content},
                });
                p.line(&line.to_string());
            }
            p.finish(false, String::new(), None).owner_unread
        };
        assert_eq!(unread(&[]), 3);
        assert_eq!(unread(&["yard"]), 3);
        assert_eq!(unread(&["yard", "Yes."]), 2);
        assert_eq!(unread(&["yard", "Yes.", "Yes.\n"]), 1);
        assert_eq!(unread(&["yard", "a message sent mid-run"]), 3);
        assert_eq!(unread(&["Not on Friday."]), 0);
    }

    #[test]
    fn argv_starts_or_resumes_with_writes_enabled() {
        let fresh = argv("claude-sonnet-5-5", None, Session::Fresh("sid"));
        assert_eq!(
            fresh,
            [
                "-p",
                "--input-format",
                "stream-json",
                "--replay-user-messages",
                "--output-format",
                "stream-json",
                "--verbose",
                "--model",
                "claude-sonnet-5-5",
                "--permission-mode",
                "auto",
                "--session-id",
                "sid"
            ]
        );
        let resume = argv("m", Some("high"), Session::Resume("sid"));
        assert!(resume.windows(2).any(|w| w == ["--effort", "high"]));
        assert!(resume.windows(2).any(|w| w == ["--resume", "sid"]));
        assert!(!resume.iter().any(|a| a == "--session-id"));
    }

    #[test]
    fn a_repeated_message_counts_once_at_its_latest_usage() {
        let mut p = Parser::new(false);
        let turn = |out: u64| {
            format!(
                r#"{{"type":"assistant","message":{{"id":"m1","usage":{{"input_tokens":3,"output_tokens":{out}}}}}}}"#
            )
        };
        let mut events = p.line(&turn(1));
        events.extend(p.line(&turn(9)));
        // A repeat with nothing more counted adds no event.
        events.extend(p.line(&turn(9)));
        let sum = events.iter().fold(Usage::default(), |mut sum, e| {
            if let Event::Usage(u) = e {
                sum.add(u);
            }
            sum
        });
        assert_eq!((events.len(), sum.input, sum.output), (3, 3, 9));
        let out = p.finish(false, String::new(), None);
        assert_eq!(out.usage.output, 9);
        assert_eq!(out.error.as_deref(), Some(NO_RESULT));
    }

    #[test]
    fn the_last_turn_is_kept_whole_though_its_repeat_adds_only_the_growth() {
        let mut p = Parser::new(false);
        let turn = |out: u64, read: u64| {
            format!(
                r#"{{"type":"assistant","message":{{"id":"m1","usage":{{"input_tokens":3,"cache_read_input_tokens":{read},"output_tokens":{out}}}}}}}"#
            )
        };
        p.line(&turn(1, 90_000));
        // The repeat's event holds only what grew, a context count of nil.
        let repeat = p.line(&turn(9, 90_000));
        assert!(matches!(&repeat[..], [Event::Usage(u)] if u.cache_read == 0 && u.output == 8));
        let out = p.finish(false, String::new(), None);
        assert_eq!((out.last_turn.input, out.last_turn.cache_read), (3, 90_000));
    }

    #[test]
    fn synthetic_error_does_not_claim_first_response() {
        let mut p = Parser::new(false);
        for line in include_str!("../tests/streams/harness-error.stdout").lines() {
            assert!(
                !p.line(line)
                    .iter()
                    .any(|e| matches!(e, Event::Call1Usage { .. }))
            );
        }
        assert!(
            p.line(r#"{"type":"assistant","message":{"usage":{"input_tokens":7}}}"#)
                .iter()
                .any(|e| matches!(e, Event::Call1Usage { input: Some(7), .. }))
        );
    }

    #[test]
    fn first_response_usage_is_emitted_once_and_not_replaced_by_later_calls() {
        let mut p = Parser::new(false);
        let first = p.line(r#"{"type":"assistant","message":{"id":"a","usage":{"input_tokens":7,"cache_read_input_tokens":8,"cache_creation_input_tokens":9}}}"#);
        assert!(first.iter().any(|e| matches!(
            e,
            Event::Call1Usage {
                input: Some(7),
                cache_read: Some(8),
                cache_write: Some(9)
            }
        )));
        let later =
            p.line(r#"{"type":"assistant","message":{"id":"b","usage":{"input_tokens":99}}}"#);
        assert!(!later.iter().any(|e| matches!(e, Event::Call1Usage { .. })));
        let mut missing = Parser::new(false);
        missing.line(r#"{"type":"assistant","message":{"id":"a"}}"#);
        assert!(
            !missing
                .line(r#"{"type":"assistant","message":{"id":"b","usage":{"input_tokens":99}}}"#)
                .iter()
                .any(|e| matches!(e, Event::Call1Usage { .. }))
        );
    }

    #[test]
    fn a_tool_result_ends_the_tool_window() {
        let mut p = Parser::new(false);
        p.line(r#"{"type":"assistant","message":{"id":"m","content":[{"type":"tool_use","id":"t1"}]}}"#);
        assert!(p.in_tool());
        p.line(
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1"}]}}"#,
        );
        assert!(!p.in_tool());
    }

    #[test]
    fn text_and_tool_calls_are_events_once_each() {
        let mut p = Parser::new(false);
        let call = r#"{"type":"assistant","message":{"id":"m1","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}]}}"#;
        let mut events = p.line(call);
        events.extend(p.line(call));
        events.extend(p.line(
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"a"},{"type":"text","text":"b"}],"is_error":true}]}}"#,
        ));
        let said = r#"{"type":"assistant","message":{"id":"m2","content":[{"type":"thinking","thinking":"private"},{"type":"text","text":"done"}]}}"#;
        events.extend(p.line(said));
        events.extend(p.line(said));
        p.line(r#"{"type":"assistant","message":{"id":"m3","content":[{"type":"tool_use","id":"t2","name":"Read","input":{}}]}}"#);
        events.extend(p.flush());
        assert_eq!(
            events,
            [
                Event::Call1Usage {
                    input: None,
                    cache_read: None,
                    cache_write: None,
                },
                Event::Tool {
                    name: "Bash".into(),
                    input: r#"{"command":"ls"}"#.into(),
                    result: "a\nb".into(),
                    failed: true,
                    action: None,
                },
                Event::Said("done".into()),
                Event::Tool {
                    name: "Read".into(),
                    input: "{}".into(),
                    result: String::new(),
                    failed: false,
                    action: None,
                },
            ]
        );
    }

    #[test]
    fn limit_phrases() {
        assert!(is_limit("You've hit your limit · resets 5pm"));
        assert!(is_limit("Claude AI usage limit reached|1765000000"));
        assert!(!is_limit("There's an issue with the selected model"));
    }

    #[test]
    fn a_one_shot_start_takes_one_turn_and_keeps_no_session() {
        let once = crate::Startup {
            one_shot: true,
            ..crate::Startup::default()
        };
        assert_eq!(
            startup_args(&once)[2..],
            ["--max-turns", "1", "--no-session-persistence"].map(String::from)
        );
    }

    #[test]
    fn an_activation_starts_stripped_with_its_fixed_part_in_the_system_prompt() {
        let fresh = crate::Startup {
            one_shot: false,
            tools: Some(vec!["Bash".into(), "WebFetch".into()]),
            system_file: Some("/jobs/A-1/system.md".into()),
            settings_file: Some("/jobs/A-1/settings.json".into()),
            compact_window: None,
        };
        assert_eq!(
            startup_args(&fresh),
            [
                "--disable-slash-commands",
                "--strict-mcp-config",
                "--tools",
                "Bash,WebFetch",
                "--append-system-prompt-file",
                "/jobs/A-1/system.md",
                "--settings",
                "/jobs/A-1/settings.json",
            ]
            .map(String::from)
        );
        // A resume keeps the system prompt its session started with, and
        // is given its settings again.
        let resumed = crate::Startup {
            one_shot: false,
            tools: Some(vec!["Bash".into()]),
            system_file: None,
            settings_file: Some("/jobs/A-2/settings.json".into()),
            compact_window: None,
        };
        assert_eq!(
            startup_args(&resumed),
            [
                "--disable-slash-commands",
                "--strict-mcp-config",
                "--tools",
                "Bash",
                "--settings",
                "/jobs/A-2/settings.json",
            ]
            .map(String::from)
        );
        assert_eq!(
            startup_args(&crate::Startup::default()),
            ["--disable-slash-commands", "--strict-mcp-config"].map(String::from)
        );
        assert!(STARTUP_ENV.contains(&("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1")));
        assert!(STARTUP_ENV.contains(&("CLAUDE_CODE_DISABLE_CLAUDE_MDS", "1")));
        assert!(STARTUP_ENV.contains(&("ENABLE_CLAUDEAI_MCP_SERVERS", "false")));
    }

    #[test]
    fn retention_is_given_as_a_settings_argument() {
        assert_eq!(
            keep_args(60),
            ["--settings", "{\"cleanupPeriodDays\":60}"].map(String::from)
        );
    }

    #[test]
    fn a_directorys_sessions_are_kept_under_its_path_with_dashes() {
        let var = |name: &str| match name {
            "HOME" => Some("/home/lane".to_string()),
            _ => None,
        };
        let dir = sessions_dir(std::path::Path::new("/srv/work/t-230.x"), &var);
        assert_eq!(
            dir,
            Some(std::path::PathBuf::from(
                "/home/lane/.claude/projects/-srv-work-t-230-x"
            ))
        );
        let config = |name: &str| match name {
            "CLAUDE_CONFIG_DIR" => Some("/etc/cc".to_string()),
            _ => None,
        };
        let dir = sessions_dir(std::path::Path::new("/w"), &config);
        assert_eq!(dir, Some(std::path::PathBuf::from("/etc/cc/projects/-w")));
        assert_eq!(sessions_dir(std::path::Path::new("/w"), &|_| None), None);
    }
}
