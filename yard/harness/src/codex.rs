//! Codex `exec --json` stream interpretation, not a configured driver.
//!
//! Adapted from switchyard `delegate/src/backends/codex/mod.rs` at commit
//! 06aa6f2: thread id, last completed agent message, turn completion and
//! failure, and input less cached input are retained. Yard emits its own
//! events and treats unreadable records as errors rather than ignoring them.
//! Delegate's process spawning, progress snapshots and STATUS suffix are
//! deliberately left for the driver slice; Yard represents failures in
//! `Outcome`. Costs are estimates from `pricing`, not Codex charges.

use crate::claude::{NO_RESULT, is_limit};
use crate::{Event, Outcome, Usage};
use serde_json::Value;

/// Incrementally reads one Codex turn.
#[derive(Debug, Default)]
pub struct Parser {
    session: Option<String>,
    text: Option<String>,
    usage: Option<Usage>,
    completed: bool,
    error: Option<String>,
    unreadable: bool,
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
                Some(_) => {}
                None => self.unreadable = true,
            },
            "turn.completed" => {
                self.completed = true;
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
            _ => {}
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
        if let Some(u) = self.usage {
            out.cost_usd = crate::pricing::cost(model, &u);
            out.cost_estimated = out.cost_usd.is_some();
        }
        let failure = if let Some(error) = self.error {
            Some(error)
        } else if self.unreadable {
            Some("unreadable Codex stream".to_string())
        } else if !clean_exit || !self.completed || self.text.is_none() {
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
