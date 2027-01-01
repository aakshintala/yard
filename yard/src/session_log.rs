//! The session log's writing side (`docs/design/harness.md`, section 3):
//! the supervisor of a `builtin` job turns each event of the harness's
//! stream into a line of `events.jsonl`, with secrets removed and then cut.
//!
//! Removal comes first, over the whole text as the harness gave it, and the
//! cuts measure what is left (D-221-1). A cut can split a secret so that no
//! pattern matches either half; removal on the uncut text finds it whole.
//! A cut that would fall inside a `[removed:<kind>]` marker falls before
//! it, so a marker is never split either.
//!
//! What is removed, each leaving `[removed:<kind>]`:
//! - `secret`: every value of the job's environment that names a secret
//!   (see [`secret_values`]), matched exactly wherever it appears.
//! - `github`, `api_key`, `bearer`, `pem`, `aws`: the built-in shapes.
//! - `pattern`: what `[session_log] remove` adds.
//!
//! The home directory of the job's user becomes `~`. That is a path made
//! portable, not a secret: it leaves no marker and is not counted.
//!
//! The shared remover, token patterns and log rules live in
//! `values::secret_removal`, re-exported here for existing callers.

#[allow(unused_imports)] // Keep the former constant path.
pub(crate) use crate::values::constants::KEEP_AFTER_CLOSE_DAYS;
#[allow(unused_imports)] // preserve the former shared token-pattern path
pub(crate) use crate::values::secret_removal::GITHUB_TOKEN;
pub use crate::values::secret_removal::LogRules;
pub(crate) use crate::values::secret_removal::{
    KEEP_DAYS, Redactor, TOOL_INPUT_MAX_BYTES, TOOL_RESULT_MAX_BYTES, TOOL_RESULT_MAX_LINES,
};
use serde_json::{Value, json};

pub(crate) mod recover;

/// The values of the environment that are secrets: the lane's token and
/// the git and GitHub tokens yard sets, and any variable whose name says it
/// holds a token, key, secret or password.
pub(crate) fn secret_values<'a>(env: impl IntoIterator<Item = (&'a str, &'a str)>) -> Vec<String> {
    env.into_iter()
        .filter(|(name, _)| secret_name(name))
        .map(|(_, value)| value.to_string())
        .filter(|value| !value.is_empty())
        .collect()
}

/// Whether an environment variable's name marks its value secret.
pub(crate) fn secret_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    [
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "API_KEY",
        "PRIVATE_KEY",
    ]
    .iter()
    .any(|word| upper.contains(word))
        || upper.ends_with("_KEY")
}

/// `text` cut to at most `max` bytes, never inside a character or a
/// `[removed:<kind>]` marker: a cut that would fall inside one falls before
/// it. Returns what is kept.
pub(crate) fn cut_bytes(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut cut = max;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    // A marker holds no `[` after its first, so the last one before the
    // cut starts any marker the cut falls in.
    if let Some(start) = text[..cut].rfind('[')
        && text[start..].starts_with("[removed:")
        && text[start..].find(']').is_none_or(|end| start + end >= cut)
    {
        cut = start;
    }
    &text[..cut]
}

/// The first `lines` lines of `text`, then cut at `max` bytes as
/// [`cut_bytes`] cuts.
pub(crate) fn cut_lines(text: &str, lines: usize, max: usize) -> &str {
    let mut end = text.len();
    if lines == 0 {
        end = 0;
    } else if let Some((at, _)) = text.match_indices('\n').nth(lines - 1) {
        end = at;
    }
    cut_bytes(&text[..end], max)
}

/// A harness without a permission event can still report a guard's refusal
/// as a tool result. Do not confuse an ordinary OS permission error with it.
pub(crate) fn is_guard_refusal(result: &str) -> bool {
    let text = result.to_ascii_lowercase();
    text.contains("user denied permission")
        || text.contains("the user doesn't want to proceed")
        || text.contains("permission check failed for command")
        || text.contains("denied by the claude code auto mode classifier")
}

/// Read either harness spelling of a command, including wrapped JSON input.
fn tool_command(input: &str) -> Option<String> {
    let value: Value = serde_json::from_str(input).ok()?;
    let value = match value {
        Value::String(s) => serde_json::from_str(&s).ok()?,
        other => other,
    };
    value
        .get("command")
        .or_else(|| value.get("CommandLine"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Remove secrets from serialized tool arguments without letting JSON escapes
/// hide a secret value. Unchanged JSON retains the adapter's exact bytes.
pub(crate) fn clean_tool_input(redactor: &Redactor, input: &str) -> (String, u32) {
    // Examine the original strings, never text that already contains generated
    // removal markers. A nested JSON document can escape a secret more than
    // once, beyond the two spellings the ordinary remover recognizes.
    fn nested_has_secret(redactor: &Redactor, value: &Value) -> bool {
        match value {
            Value::String(text) => {
                if let Ok(nested @ (Value::Object(_) | Value::Array(_))) =
                    serde_json::from_str::<Value>(text)
                {
                    redactor.remove(text).1 != 0 || nested_has_secret(redactor, &nested)
                } else {
                    false
                }
            }
            Value::Array(items) => items.iter().any(|item| nested_has_secret(redactor, item)),
            Value::Object(items) => items.values().any(|item| nested_has_secret(redactor, item)),
            _ => false,
        }
    }
    // The serialized and decoded views must agree. This also catches secrets
    // hidden by an extra layer of escaping inside an otherwise ordinary shell
    // command, without ever applying the remover to its own markers.
    fn agrees(redactor: &Redactor, before: &Value, after: &Value) -> bool {
        match (before, after) {
            (Value::String(a), Value::String(b)) => redactor.remove(a).0 == *b,
            (Value::Array(a), Value::Array(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| agrees(redactor, a, b))
            }
            (Value::Object(a), Value::Object(b)) => {
                a.len() == b.len()
                    && a.iter().all(|(key, value)| {
                        b.get(key)
                            .is_some_and(|other| agrees(redactor, value, other))
                    })
            }
            _ => before == after,
        }
    }
    let (clean, count) = redactor.remove(input);
    let before = serde_json::from_str::<Value>(input).ok();
    let after = serde_json::from_str::<Value>(&clean).ok();
    if before.as_ref().is_some_and(|value| {
        nested_has_secret(redactor, value)
            || after
                .as_ref()
                .is_none_or(|clean| !agrees(redactor, value, clean))
    }) {
        // Do not attempt to merge redacted nested JSON back into a separately
        // redacted outer document: that would scan generated markers as if
        // they were original text. Fail closed instead.
        return ("\"[removed:secret]\"".to_string(), count.max(1));
    }
    (clean, count)
}

/// Scrub a handoff without changing its JSON shape. Strings containing nested
/// JSON with secrets are removed whole, without rescanning generated markers.
/// A secret in a field name is refused rather than changing the form's schema.
pub(crate) fn clean_handoff(redactor: &Redactor, input: &str) -> Result<String, &'static str> {
    fn contains_secret(redactor: &Redactor, value: &Value) -> bool {
        match value {
            Value::String(text) => {
                redactor.remove(text).1 != 0
                    || serde_json::from_str::<Value>(text)
                        .ok()
                        .is_some_and(|nested| contains_secret(redactor, &nested))
            }
            Value::Array(items) => items.iter().any(|item| contains_secret(redactor, item)),
            Value::Object(items) => items.iter().any(|(key, value)| {
                redactor.remove(key).1 != 0 || contains_secret(redactor, value)
            }),
            _ => false,
        }
    }
    fn scrub(redactor: &Redactor, value: &mut Value) -> Result<(), &'static str> {
        match value {
            Value::String(text) => {
                let nested_secret = serde_json::from_str::<Value>(text)
                    .ok()
                    .is_some_and(|nested| contains_secret(redactor, &nested));
                *text = if nested_secret {
                    "[removed:secret]".into()
                } else {
                    redactor.remove(text).0
                };
            }
            Value::Array(items) => {
                for item in items {
                    scrub(redactor, item)?;
                }
            }
            Value::Object(items) => {
                for (key, value) in items {
                    if redactor.remove(key).0 != *key {
                        return Err("a handoff field name cannot be scrubbed");
                    }
                    scrub(redactor, value)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    let mut form: Value = serde_json::from_str(input).map_err(|_| "invalid handoff JSON")?;
    scrub(redactor, &mut form)?;
    serde_json::to_string(&form).map_err(|_| "cannot encode scrubbed handoff")
}

/// Writes a run's events as lines of `events.jsonl`, each with its secrets
/// removed before it exists anywhere but in memory.
#[derive(Debug, Clone)]
pub(crate) struct Writer {
    redactor: Redactor,
    rules: LogRules,
    /// Refusals already reported by the harness, keyed to the later tool event.
    denied: std::collections::HashSet<String>,
    /// Markers left over the run so far.
    pub(crate) removed: u64,
}

impl Writer {
    pub(crate) fn new(redactor: Redactor, rules: LogRules) -> Writer {
        Writer {
            redactor,
            rules,
            denied: std::collections::HashSet::new(),
            removed: 0,
        }
    }

    fn clean(&mut self, text: &str, removed: &mut u32) -> String {
        let (clean, found) = self.redactor.remove(text);
        *removed += found;
        clean
    }

    /// The line for `event`, written at `at` (ms since the epoch). None for
    /// an event the log does not keep: the session id is on the job.
    pub(crate) fn line(&mut self, event: &harness::Event, at: i64) -> Option<Value> {
        let mut removed = 0;
        let line = match event {
            harness::Event::Session(_) => return None,
            harness::Event::Call1Usage {
                input,
                cache_read,
                cache_write,
            } => json!({
                "kind": "call1_usage", "at": at, "input": input,
                "cache_read": cache_read, "cache_write": cache_write}),
            harness::Event::Usage(usage) => json!({"kind": "usage", "at": at,
                "input": usage.input, "output": usage.output,
                "cache_read": usage.cache_read, "cache_write": usage.cache_write}),
            harness::Event::Compacted { before, after } => {
                json!({"kind": "compacted", "at": at, "before": before, "after": after})
            }
            harness::Event::Told(text) => {
                json!({"kind": "told", "at": at, "text": self.clean(text, &mut removed)})
            }
            harness::Event::Said(text) => {
                json!({"kind": "said", "at": at, "text": self.clean(text, &mut removed)})
            }
            harness::Event::Tool {
                name,
                input,
                result,
                failed,
                action,
            } => {
                let denied = action.as_ref().is_some_and(|id| self.denied.remove(id))
                    || (*failed && is_guard_refusal(result));
                let original_command = tool_command(input);
                let command = original_command.as_deref().map(|command| {
                    let (clean, removed) = self.redactor.remove(command);
                    let verification = if removed != 0 || clean.contains("[removed:") {
                        Some("a secret was removed")
                    } else if !self.redactor.home_round_trips(command, &clean) {
                        Some("the home-directory replacement is ambiguous")
                    } else {
                        None
                    };
                    let home = clean != command && verification.is_none();
                    (clean, verification, home)
                });
                let name = self.clean(name, &mut removed);
                let (input, input_removed) = clean_tool_input(&self.redactor, input);
                removed += input_removed;
                let (result, result_removed) = clean_tool_input(&self.redactor, result);
                removed += result_removed;
                let kept_input = if denied {
                    input.as_str()
                } else {
                    cut_bytes(&input, self.rules.tool_input_max_bytes)
                };
                let kept_result = cut_lines(
                    &result,
                    self.rules.tool_result_max_lines,
                    TOOL_RESULT_MAX_BYTES,
                );
                let left_out =
                    (input.len() - kept_input.len()) + (result.len() - kept_result.len());
                // A marker the cut took away is not one left: `removed`
                // counts what the stored event shows.
                let cut_markers = input[kept_input.len()..].matches("[removed:").count()
                    + result[kept_result.len()..].matches("[removed:").count();
                removed = removed.saturating_sub(cut_markers as u32);
                let mut line = json!({"kind": "tool", "at": at, "name": name, "text": kept_input,
                    "result": kept_result, "failed": failed, "left_out": left_out});
                if let Some(action) = action {
                    line["action"] = action.as_str().into();
                }
                if denied && let Some((command, verification, home)) = command {
                    let verification = if input_removed != 0 || input.contains("[removed:") {
                        Some("a secret was removed")
                    } else {
                        verification
                    };
                    // Read the command back from the scrubbed arguments. A
                    // command can itself contain JSON-escaped secrets that a
                    // direct removal on its raw string cannot recognize.
                    let safe_command = tool_command(&input);
                    if let Some(safe_command) = safe_command {
                        line["denied_command"] = safe_command.into();
                    } else if input_removed == 0 {
                        line["denied_command"] = command.into();
                    } else {
                        line["denied_command"] = "[removed:secret]".into();
                    }
                    line["denied_home"] = home.into();
                    if let Some(reason) = verification {
                        line["denied_unverified"] = reason.into();
                    }
                }
                line
            }
            harness::Event::Permission {
                action,
                decision,
                decided_by,
                reason,
                reviewer_model,
                stage,
            } => {
                if decision == "deny"
                    && matches!(
                        decided_by.as_str(),
                        "reviewer" | "no_reviewer" | "budget" | "completion"
                    )
                    && let Some(action) = action
                {
                    self.denied.insert(action.clone());
                }
                let reason = self.clean(reason, &mut removed);
                let mut line = json!({"kind": "permission", "at": at, "text": reason,
                    "action": action, "decision": decision, "decided_by": decided_by});
                if let Some(model) = reviewer_model {
                    line["reviewer_model"] = model.as_str().into();
                }
                if let Some(stage) = stage {
                    line["stage"] = (*stage).into();
                }
                line
            }
            harness::Event::ReviewerUsage {
                generation,
                purpose,
                action,
                model,
                input,
                output,
                cache_read,
                cache_write,
                cost,
                subscription,
            } => {
                let mut line = json!({"kind": "reviewer_usage", "at": at,
                    "generation": generation, "purpose": purpose, "model": model,
                    "input": input, "output": output, "cache_read": cache_read,
                    "cache_write": cache_write, "cost": cost, "subscription": subscription});
                if let Some(action) = action {
                    line["action"] = action.as_str().into();
                }
                line
            }
        };
        Some(self.counted(line, removed))
    }

    /// The run's `end`: its outcome, and the harness's own error or limit
    /// message with its secrets removed.
    pub(crate) fn end(&mut self, at: i64, outcome: Value, message: Option<&str>) -> Value {
        let mut removed = 0;
        let text = message
            .map(|m| self.clean(m, &mut removed))
            .unwrap_or_default();
        let mut line = json!({"kind": "end", "at": at, "text": text});
        if let (Some(line), Value::Object(outcome)) = (line.as_object_mut(), outcome) {
            line.extend(outcome);
        }
        self.counted(line, removed)
    }

    fn counted(&mut self, mut line: Value, removed: u32) -> Value {
        if removed > 0 {
            line["removed"] = removed.into();
            self.removed += u64::from(removed);
        }
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn github() -> String {
        format!("ghp_{}", "A1b2C3d4E5".repeat(4))
    }

    fn writer(rules: LogRules, secrets: &[&str], home: Option<&str>) -> Writer {
        let redactor = Redactor::new(
            &rules,
            secrets.iter().map(ToString::to_string).collect(),
            home.map(String::from),
        )
        .unwrap();
        Writer::new(redactor, rules)
    }

    #[test]
    fn refused_calls_keep_full_input_without_secrets_and_mark_home_ambiguity() {
        let home = "/home/lane-user";
        let secret = "lane-secret-123456789";
        let mut log = writer(LogRules::default(), &[secret], Some(home));
        let mut tool = |command: &str, denied: bool| {
            if denied {
                log.line(
                    &harness::Event::Permission {
                        action: Some("a".into()),
                        decision: "deny".into(),
                        decided_by: "reviewer".into(),
                        reason: "refused".into(),
                        reviewer_model: None,
                        stage: None,
                    },
                    1,
                );
            }
            log.line(
                &harness::Event::Tool {
                    name: "shell".into(),
                    input: json!({"command":command}).to_string(),
                    result: "refused".into(),
                    failed: denied,
                    action: Some("a".into()),
                },
                2,
            )
            .unwrap()
        };
        let long = format!("printf '%s' '{}'", "x".repeat(2500));
        let allowed = tool(&long, false);
        assert_eq!(allowed["text"].as_str().unwrap().len(), 2000);
        let refused = tool(&long, true);
        assert_eq!(refused["denied_command"], long);
        assert!(refused["text"].as_str().unwrap().len() > 2000);
        let with_secret = tool(&format!("echo {secret}"), true);
        assert!(!with_secret.to_string().contains(secret));
        assert_eq!(with_secret["denied_unverified"], "a secret was removed");
        let with_home = tool(&format!("cat {home}/file"), true);
        assert_eq!(with_home["denied_command"], "cat ~/file");
        assert_eq!(with_home["denied_home"], true);
        assert!(with_home["denied_unverified"].is_null());
        let ambiguous = tool(&format!("cat {home}/file ~/other"), true);
        assert_eq!(
            ambiguous["denied_unverified"],
            "the home-directory replacement is ambiguous"
        );
    }

    #[test]
    fn nested_secrets_do_not_rescan_generated_markers() {
        let redactor = Redactor::new(
            &LogRules::default(),
            vec!["e".into(), "quoted\"secret".into()],
            None,
        )
        .unwrap();
        let input = json!({"command": json!({"value": "quoted\"secret"}).to_string()}).to_string();
        let (clean, removed) = clean_tool_input(&redactor, &input);
        assert!(removed > 0);
        assert_eq!(clean, "\"[removed:secret]\"");
        assert!(!clean.contains("quoted"));

        let fake_marker = json!({"command": "[removed:secret]"}).to_string();
        let (clean, _) = clean_tool_input(&redactor, &fake_marker);
        assert!(!clean.contains("[removed:secret]secret"));
        assert_ne!(clean, fake_marker);
    }

    #[test]
    fn handoff_scrubs_encoded_secrets_without_changing_the_form_shape() {
        let secret = "quoted\"secret\nwith-newline";
        let redactor = Redactor::new(&LogRules::default(), vec![secret.into()], None).unwrap();
        let encoded = serde_json::to_string(&serde_json::to_string(secret).unwrap()).unwrap();
        let form = json!({"blocked": {"kind": "denied", "command": encoded}, "summary": format!("refused {secret}")});
        let clean = clean_handoff(&redactor, &form.to_string()).unwrap();
        assert!(!clean.contains(secret));
        let clean: Value = serde_json::from_str(&clean).unwrap();
        assert_eq!(clean["blocked"]["kind"], "denied");
        assert_eq!(clean["blocked"]["command"], "[removed:secret]");
        assert_eq!(clean["summary"], "refused [removed:secret]");
        let bad_key = json!({secret: "value"}).to_string();
        assert!(clean_handoff(&redactor, &bad_key).is_err());
    }

    #[test]
    fn json_escaped_secret_cannot_reach_the_session_record() {
        let secret = "quoted\"secret\nwith-newline";
        let mut log = writer(LogRules::default(), &[secret], None);
        log.line(
            &harness::Event::Permission {
                action: Some("call".into()),
                decision: "deny".into(),
                decided_by: "reviewer".into(),
                reason: "refused".into(),
                reviewer_model: None,
                stage: None,
            },
            1,
        );
        let line = log
            .line(
                &harness::Event::Tool {
                    name: "shell".into(),
                    input: json!({"command": format!("echo {secret}")}).to_string(),
                    result: "refused".into(),
                    failed: true,
                    action: Some("call".into()),
                },
                2,
            )
            .unwrap();
        let saved = line.to_string();
        assert!(!saved.contains("with-newline"), "{saved}");
        assert_eq!(line["denied_unverified"], "a secret was removed");
        let other_argument = log
            .line(
                &harness::Event::Tool {
                    name: "shell".into(),
                    input: json!({"command": "echo safe", "description": secret}).to_string(),
                    result: "The user doesn't want to proceed".into(),
                    failed: true,
                    action: None,
                },
                3,
            )
            .unwrap();
        assert!(!other_argument.to_string().contains("with-newline"));
        assert_eq!(other_argument["denied_unverified"], "a secret was removed");
        let nested = json!({"value": secret}).to_string();
        log.line(
            &harness::Event::Permission {
                action: Some("nested".into()),
                decision: "deny".into(),
                decided_by: "reviewer".into(),
                reason: "refused".into(),
                reviewer_model: None,
                stage: None,
            },
            4,
        );
        let line = log
            .line(
                &harness::Event::Tool {
                    name: "shell".into(),
                    input: json!({"command": nested}).to_string(),
                    result: json!({"reason": secret}).to_string(),
                    failed: true,
                    action: Some("nested".into()),
                },
                5,
            )
            .unwrap();
        assert!(!line.to_string().contains("with-newline"));
        assert_eq!(line["denied_unverified"], "a secret was removed");
        assert_eq!(line["denied_command"], "[removed:secret]");
    }

    #[test]
    fn antigravity_refusal_keeps_the_command_and_verifies_home() {
        let mut log = writer(LogRules::default(), &[], Some("/home/lane-user"));
        let line = log
            .line(
                &harness::Event::Tool {
                    name: "run_command".into(),
                    input: json!({"CommandLine": "cat /home/lane-user/file\nprintf done"})
                        .to_string(),
                    result: "Permission check failed for command".into(),
                    failed: true,
                    action: None,
                },
                1,
            )
            .unwrap();
        assert_eq!(line["denied_command"], "cat ~/file\nprintf done");
        assert_eq!(line["denied_home"], true);
        assert!(line.get("denied_unverified").is_none());
    }

    #[test]
    fn first_response_usage_keeps_missing_counts_null() {
        let mut log = writer(LogRules::default(), &[], None);
        let line = log
            .line(
                &harness::Event::Call1Usage {
                    input: Some(7),
                    cache_read: None,
                    cache_write: Some(0),
                },
                123,
            )
            .unwrap();
        assert_eq!(line["kind"], "call1_usage");
        assert_eq!(line["input"], 7);
        assert!(line["cache_read"].is_null());
        assert_eq!(line["cache_write"], 0);
    }

    #[test]
    fn a_secret_in_a_reviewers_reason_is_removed() {
        let mut log = writer(LogRules::default(), &[], None);
        let token = github();
        let line = log
            .line(
                &harness::Event::Permission {
                    action: Some("a1".into()),
                    decision: "deny".into(),
                    decided_by: "reviewer".into(),
                    reason: format!("sends {token} out"),
                    reviewer_model: Some("p/judge".into()),
                    stage: Some(2),
                },
                1,
            )
            .unwrap();
        assert_eq!(line["text"], "sends [removed:github] out");
        assert_eq!(line["removed"], 1);
        assert_eq!(line["stage"], 2);
    }

    /// Every kind is removed from a tool's input, a tool's result and the
    /// model's text, and each removal is counted.
    #[test]
    fn each_kind_is_removed_from_input_result_and_text() {
        let lane = format!("lane-token-{}", "x".repeat(20));
        let pem = "-----BEGIN RSA PRIVATE KEY-----\nMIIEow\nIBAAK\n-----END RSA PRIVATE KEY-----";
        let tokens = [
            ("secret", lane.clone()),
            ("github", github()),
            ("github", format!("github_pat_{}", "Ab1_".repeat(10))),
            ("api_key", format!("sk-ant-api03-{}", "k".repeat(30))),
            ("api_key", format!("sk-proj-{}", "Zz9".repeat(10))),
            ("bearer", format!("Bearer {}", "eyJ.abc-def_ghi".repeat(2))),
            ("pem", pem.to_string()),
            ("aws", format!("AKIA{}", "ABCDEFGH23456789")),
            ("pattern", "corp-internal-4242".to_string()),
        ];
        let rules = LogRules {
            remove: vec![r"corp-internal-\d+".to_string()],
            ..LogRules::default()
        };
        for (kind, token) in &tokens {
            let mut log = writer(rules.clone(), &[&lane], None);
            let input = json!({"command": format!("curl -H '{token}' x")}).to_string();
            let tool = harness::Event::Tool {
                name: "Bash".into(),
                input,
                result: format!("ok\n{token}\n"),
                failed: false,
                action: None,
            };
            let said = harness::Event::Said(format!("I used {token} there"));
            let tool = log.line(&tool, 1).unwrap();
            let said = log.line(&said, 2).unwrap();
            let marker = format!("[removed:{kind}]");
            for line in [&tool, &said] {
                let text = line.to_string();
                let secret = match *kind {
                    "bearer" => token.trim_start_matches("Bearer "),
                    _ => token.as_str(),
                };
                let first = secret.lines().next().unwrap();
                assert!(!text.contains(first), "{kind}: {text}");
                assert!(text.contains(&marker), "{kind}: {text}");
            }
            assert_eq!(tool["removed"], 2, "{kind}: {tool}");
            assert_eq!(said["removed"], 1, "{kind}: {said}");
            assert_eq!(log.removed, 3, "{kind}");
        }
    }

    /// A token in GitHub's current shape, `ghs_<digits>_` and three parts
    /// joined by dots, is removed whole wherever it appears.
    #[test]
    fn a_github_token_of_the_new_shape_is_removed_whole() {
        let token = format!(
            "ghs_1234567_{}.{}.{}",
            "A1b2C3".repeat(6),
            "d4E5f6".repeat(43).get(..254).unwrap(),
            "g7H-i8_".repeat(7).get(..43).unwrap(),
        );
        let redactor = Redactor::new(&LogRules::default(), Vec::new(), None).unwrap();
        for (before, after) in [
            ("", ""),
            (r#"{"token":""#, r#""}"#),
            ("https://x-access-token:", "@example.com/o/r.git"),
            ("The token is ", "."),
        ] {
            let (out, removed) = redactor.remove(&format!("{before}{token}{after}"));
            assert_eq!(out, format!("{before}[removed:github]{after}"));
            assert_eq!(removed, 1);
        }
    }

    /// The home directory is made `~` and counted as nothing: five home
    /// paths and one token count one.
    #[test]
    fn the_home_directory_is_not_a_removal() {
        let home = "/home/lane-user";
        let mut log = writer(LogRules::default(), &[], Some(home));
        let input = format!("cat {home}/a {home}/b {home}/c");
        let result = format!("{home}/d\n{home}\n{}", github());
        let line = log
            .line(
                &harness::Event::Tool {
                    name: "Bash".into(),
                    input,
                    result,
                    failed: false,
                    action: None,
                },
                1,
            )
            .unwrap();
        assert_eq!(log.removed, 1);
        assert_eq!(line["removed"], 1);
        assert_eq!(line["text"], "cat ~/a ~/b ~/c");
        assert_eq!(line["result"], "~/d\n~\n[removed:github]");
        // A longer name that starts with the home is not it.
        let (kept, n) = Redactor::new(&LogRules::default(), Vec::new(), Some(home.into()))
            .unwrap()
            .remove("/home/lane-user2/x");
        assert_eq!((kept.as_str(), n), ("/home/lane-user2/x", 0));
    }

    /// A token that straddles each of the three cut points is removed
    /// whole before the cut: the log holds its marker and no half of it.
    #[test]
    fn a_token_across_a_cut_is_removed_whole() {
        let token = github();
        let half = &token[..20];
        let rules = LogRules {
            tool_input_max_bytes: 100,
            tool_result_max_lines: 3,
            ..LogRules::default()
        };
        let mut log = writer(rules, &[], None);
        // The input's cut at 100 bytes falls inside the token.
        let input = format!("{}{token} tail", "i".repeat(80));
        // The result's byte cut (2,000) falls inside the token.
        let long = format!("{}{token}{}", "r".repeat(1_975), " .".repeat(25));
        // The result's line cut: the token ends the last line kept and
        // starts the first line left out.
        let lines = format!("a\nb\nc {token}\n{token} d\ne");
        for (input, result) in [
            (input.clone(), String::new()),
            (String::new(), long),
            (String::new(), lines),
        ] {
            let line = log
                .line(
                    &harness::Event::Tool {
                        name: "Bash".into(),
                        input,
                        result,
                        failed: false,
                        action: None,
                    },
                    1,
                )
                .unwrap();
            let text = line.to_string();
            assert!(text.contains("[removed:github]"), "{text}");
            assert!(!text.contains(half), "{text}");
            assert!(!text.contains(&token[20..]), "{text}");
            assert!(line["left_out"].as_u64().unwrap() > 0, "{text}");
        }
    }

    /// A secret that spans lines is removed whole before the line cut: the
    /// cut falls in the middle of it, and neither half is stored.
    #[test]
    fn a_multiline_secret_across_the_line_cut_is_removed_whole() {
        let rules = LogRules {
            remove: vec![r"(?s)corp-key-begin.*?corp-key-end".to_string()],
            tool_result_max_lines: 3,
            ..LogRules::default()
        };
        let mut log = writer(rules, &[], None);
        let result = "a\nb\ncorp-key-begin\nFRAGMENT-one\nFRAGMENT-two\ncorp-key-end\nz";
        let line = log
            .line(
                &harness::Event::Tool {
                    name: "Bash".into(),
                    input: String::new(),
                    result: result.into(),
                    failed: false,
                    action: None,
                },
                1,
            )
            .unwrap();
        assert_eq!(line["result"], "a\nb\n[removed:pattern]");
        assert_eq!(line["removed"], 1);
        let text = line.to_string();
        assert!(
            !text.contains("FRAGMENT") && !text.contains("corp-key"),
            "{text}"
        );
    }

    /// A configured pattern has its whole match removed, whatever groups it
    /// has; only the built-in `Bearer` shape keeps what is outside its group.
    #[test]
    fn a_configured_pattern_removes_its_whole_match() {
        let rules = LogRules {
            remove: vec!["corp-(alpha|beta)-[0-9]+".to_string()],
            ..LogRules::default()
        };
        let (out, n) = Redactor::new(&rules, Vec::new(), None)
            .unwrap()
            .remove("id corp-alpha-12345678 and Bearer abcdefgh12345");
        assert_eq!(out, "id [removed:pattern] and Bearer [removed:bearer]");
        assert_eq!(n, 2);
    }

    /// A secret environment value is removed whatever its length, and when
    /// it is spelt as a JSON string holds it: a quote, a backslash or a
    /// newline is escaped there.
    #[test]
    fn every_secret_value_is_removed_short_or_escaped() {
        let tricky = "pa\"ss\\w\nd";
        let mut log = writer(LogRules::default(), &["hunter2", tricky, "e"], None);
        let input = json!({"command": format!("login {tricky} hunter2")}).to_string();
        assert!(input.contains(r#"pa\"ss\\w\nd"#), "{input}");
        let line = log
            .line(
                &harness::Event::Tool {
                    name: "Bash".into(),
                    input,
                    result: format!("{tricky}\nhunter2"),
                    failed: false,
                    action: None,
                },
                1,
            )
            .unwrap();
        // One pass: the one-letter value is not looked for inside a marker.
        assert_eq!(
            line["text"],
            r#"{"command":"login [removed:secret] [removed:secret]"}"#
        );
        assert_eq!(line["result"], "[removed:secret]\n[removed:secret]");
        assert_eq!(line["removed"], 4);
        let said = log
            .line(&harness::Event::Said("hunter2 here".into()), 2)
            .unwrap();
        assert_eq!(
            said["text"],
            "[removed:secret] h[removed:secret]r[removed:secret]"
        );
    }

    /// A short exact secret inside a built-in token cannot break the
    /// token's prefix: the ranges are merged and the whole token goes.
    #[test]
    fn a_short_secret_inside_a_token_does_not_save_the_token() {
        let mut log = writer(LogRules::default(), &["p"], None);
        let token = github();
        let line = log
            .line(&harness::Event::Said(format!("use {token} now")), 1)
            .unwrap();
        assert_eq!(line["text"], "use [removed:github] now");
        assert_eq!(line["removed"], 1);
        assert!(!line.to_string().contains("A1b2C3d4E5"), "{line}");
    }

    /// A secret that lies wholly beyond a cut leaves no marker, so it is
    /// not counted.
    #[test]
    fn a_removal_cut_away_is_not_counted() {
        let rules = LogRules {
            tool_input_max_bytes: 10,
            tool_result_max_lines: 1,
            ..LogRules::default()
        };
        let mut log = writer(rules, &[], None);
        let input = format!("{} {}", "i".repeat(20), github());
        let result = format!("first\n{}", github());
        let line = log
            .line(
                &harness::Event::Tool {
                    name: "Bash".into(),
                    input,
                    result,
                    failed: false,
                    action: None,
                },
                1,
            )
            .unwrap();
        assert!(!line.to_string().contains("[removed:"), "{line}");
        assert!(line.get("removed").is_none(), "{line}");
        assert_eq!(log.removed, 0);
    }

    /// A cut that would fall inside a marker falls before it.
    #[test]
    fn a_cut_never_splits_a_marker() {
        let text = format!("{}[removed:github] tail", "x".repeat(10));
        assert_eq!(cut_bytes(&text, 15), "x".repeat(10));
        assert_eq!(
            cut_bytes(&text, 26),
            format!("{}[removed:github]", "x".repeat(10))
        );
        assert_eq!(cut_bytes("héllo", 2), "h");
        assert_eq!(cut_lines("a\nb\nc", 2, 100), "a\nb");
        assert_eq!(cut_lines("a\nb", 5, 100), "a\nb");
    }

    /// The model's text and what it was told are kept whole; its reasoning
    /// never reaches the log, since the harness gives no event for it.
    #[test]
    fn told_and_said_are_whole() {
        let mut log = writer(LogRules::default(), &[], None);
        let long = "w".repeat(10_000);
        let line = log.line(&harness::Event::Told(long.clone()), 1).unwrap();
        assert_eq!(line["text"], long);
        assert!(line.get("removed").is_none());
        assert!(log.line(&harness::Event::Session("s".into()), 1).is_none());
    }

    #[test]
    fn auto_mode_refusal_without_permission_event_keeps_full_input() {
        let mut log = writer(LogRules::default(), &[], None);
        let long = format!("printf '%s' '{}'", "x".repeat(2500));
        let logged = log
            .line(
                &harness::Event::Tool {
                    name: "shell".into(),
                    input: json!({"command": long}).to_string(),
                    result: "Permission for this action was denied by the Claude Code auto mode classifier. Reason: denied".into(),
                    failed: true,
                    action: None,
                },
                1,
            )
            .unwrap();
        assert_eq!(logged["denied_command"], long);
        assert!(logged["text"].as_str().unwrap().len() > 2000);
    }

    #[test]
    fn ordinary_permission_error_is_not_a_guard_refusal() {
        assert!(!is_guard_refusal(
            "cp: cannot create file: Permission denied"
        ));
        assert!(is_guard_refusal(
            "Permission for this action was denied by the Claude Code auto mode classifier. Reason: denied"
        ));
    }

    #[test]
    fn secret_names() {
        let env = [
            ("YARD_TOKEN", "abcdefgh12345"),
            ("GH_TOKEN", "short"),
            ("EMPTY_TOKEN", ""),
            ("AWS_SECRET_ACCESS_KEY", "abcdefghijkl"),
            ("HOME", "/home/someone-long"),
            ("PATH", "/usr/bin:/bin:/usr/local/bin"),
        ];
        assert_eq!(
            secret_values(env),
            ["abcdefgh12345", "short", "abcdefghijkl"]
        );
    }

    #[test]
    fn the_end_keeps_the_outcome_and_removes_from_the_message() {
        let mut log = writer(LogRules::default(), &[], None);
        let end = log.end(
            5,
            json!({"status": "ERROR", "ended": "exited"}),
            Some(&format!("auth failed for {}", github())),
        );
        assert_eq!(end["status"], "ERROR");
        assert_eq!(end["text"], "auth failed for [removed:github]");
        assert_eq!(end["removed"], 1);
    }
}
