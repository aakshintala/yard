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
/// `--permission-mode auto`. A fresh run gets the id `session` names.
pub fn argv(model: &str, session: Session<'_>, prompt: &str) -> Vec<String> {
    let mut args: Vec<String> = [
        "-p",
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
    match session {
        Session::Fresh(id) => args.extend(["--session-id".into(), id.into()]),
        Session::Resume(id) => args.extend(["--resume".into(), id.into()]),
    }
    args.extend(["--".into(), prompt.into()]);
    args
}

/// The session a run starts or continues.
#[derive(Debug, Clone, Copy)]
pub enum Session<'a> {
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
    in_tool: bool,
    /// Each turn's message id and its latest usage. The stream repeats a
    /// message with a growing output count.
    turns: Vec<(String, Usage)>,
    result: Option<Value>,
    saw_stdout: bool,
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

    /// True while the model's last action was a tool call that has not
    /// been followed by text: the tool idle window applies.
    pub fn in_tool(&self) -> bool {
        self.in_tool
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
                self.version = str_at(&ev, "/claude_code_version").map(String::from);
                self.model = str_at(&ev, "/model").map(String::from);
            }
            (Some("system"), Some("compact_boundary")) => events.push(Event::Compacted {
                before: u64_at(&ev, "/compact_metadata/pre_tokens"),
                after: u64_at(&ev, "/compact_metadata/post_tokens"),
            }),
            (Some("assistant"), _) => {
                for item in ev
                    .pointer("/message/content")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    match str_at(item, "/type") {
                        Some("tool_use") => self.in_tool = true,
                        Some("text") => self.in_tool = false,
                        _ => {}
                    }
                }
                if let (Some(id), Some(usage)) = (
                    str_at(&ev, "/message/id"),
                    ev.pointer("/message/usage").map(usage_of),
                ) {
                    match self.turns.iter_mut().find(|(t, _)| t == id) {
                        Some((_, seen)) => *seen = seen.most(&usage),
                        None => {
                            self.turns.push((id.to_string(), usage));
                            events.push(Event::Usage(usage));
                        }
                    }
                }
            }
            (Some("result"), _) => self.result = Some(ev),
            _ => {}
        }
        events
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
            clean_exit,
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
        // The result line's usage is this run's own turns, on a resumed
        // session too; the turns seen are the fallback.
        if let Some(u) = r.get("usage").filter(|u| u.is_object()) {
            out.usage = usage_of(u);
        }
        out.cost_usd = self_cost(&r, self.resumed);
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

/// This run's own cost as the harness reports it. `total_cost_usd` covers
/// a resumed session's earlier runs, so on a resume only the per-model
/// costs since the last result count; with neither the cost is unreported.
fn self_cost(r: &Value, resumed: bool) -> Option<f64> {
    if let Some(models) = r
        .get("model_usage_since_last_result")
        .and_then(Value::as_object)
        .filter(|m| !m.is_empty())
    {
        return models
            .values()
            .map(|m| m.get("costUSD").and_then(Value::as_f64))
            .sum();
    }
    if resumed {
        return None;
    }
    r.get("total_cost_usd").and_then(Value::as_f64)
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

    #[test]
    fn argv_starts_or_resumes_with_writes_enabled() {
        let fresh = argv("claude-sonnet-5-5", Session::Fresh("sid"), "hi");
        assert_eq!(
            fresh,
            [
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--model",
                "claude-sonnet-5-5",
                "--permission-mode",
                "auto",
                "--session-id",
                "sid",
                "--",
                "hi"
            ]
        );
        let resume = argv("m", Session::Resume("sid"), "go");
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
        assert_eq!(p.line(&turn(1)).len(), 1);
        assert!(p.line(&turn(9)).is_empty());
        let out = p.finish(false, String::new(), None);
        assert_eq!(out.usage.output, 9);
        assert_eq!(out.error.as_deref(), Some(NO_RESULT));
    }

    #[test]
    fn limit_phrases() {
        assert!(is_limit("You've hit your limit · resets 5pm"));
        assert!(is_limit("Claude AI usage limit reached|1765000000"));
        assert!(!is_limit("There's an issue with the selected model"));
    }
}
