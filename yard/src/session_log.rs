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

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The default of `[session_log] tool_input_max_bytes`.
pub(crate) const TOOL_INPUT_MAX_BYTES: usize = 2_000;
/// The default of `[session_log] tool_result_max_lines`.
pub(crate) const TOOL_RESULT_MAX_LINES: usize = 20;
/// A tool result's kept lines are cut at this many bytes.
pub(crate) const TOOL_RESULT_MAX_BYTES: usize = 2_000;
/// The default of `[session_log] keep_days`.
pub(crate) const KEEP_DAYS: u64 = 90;
/// A run of a ticket is kept at least this long after the ticket closes.
pub(crate) const KEEP_AFTER_CLOSE_DAYS: u64 = 30;

/// What a supervisor applies to the events it writes: `[session_log]` as
/// the order carries it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogRules {
    /// Regular expressions whose matches are removed, beside the built-in
    /// shapes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) remove: Vec<String>,
    #[serde(default = "default_input_max")]
    pub(crate) tool_input_max_bytes: usize,
    #[serde(default = "default_result_lines")]
    pub(crate) tool_result_max_lines: usize,
}

fn default_input_max() -> usize {
    TOOL_INPUT_MAX_BYTES
}

fn default_result_lines() -> usize {
    TOOL_RESULT_MAX_LINES
}

impl Default for LogRules {
    fn default() -> Self {
        LogRules {
            remove: Vec::new(),
            tool_input_max_bytes: TOOL_INPUT_MAX_BYTES,
            tool_result_max_lines: TOOL_RESULT_MAX_LINES,
        }
    }
}

/// A GitHub token. The second alternative is the current shape: digits, then
/// three parts joined by dots.
const GITHUB_SHAPE: &str = r"(?:gh[pousr]_[A-Za-z0-9]{36,}|gh[pousr]_[0-9]+_[A-Za-z0-9_\-]+(?:\.[A-Za-z0-9_\-]+){2}|github_pat_[A-Za-z0-9_]{22,})";

/// [`GITHUB_SHAPE`] compiled, for the session log and for
/// [`crate::ports::github::redact`].
pub(crate) static GITHUB_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    #[allow(clippy::expect_used)] // a fixed pattern, compiled by the tests
    Regex::new(GITHUB_SHAPE).expect("the GitHub token pattern compiles")
});

/// The built-in shapes: a kind, its pattern, and whether only the pattern's
/// first group is removed (a `Bearer` header keeps its name). A configured
/// pattern always has its whole match removed. A prefix that names a token is looked for even inside a word, so
/// one glued to the text before it is still found; a bare `sk-` needs a
/// word's start, as it would match ordinary words otherwise.
const SHAPES: &[(&str, &str, bool)] = &[
    (
        "pem",
        r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----(?:[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----|[\s\S]*$)",
        false,
    ),
    ("github", GITHUB_SHAPE, false),
    (
        "api_key",
        r"(?:sk-ant-[A-Za-z0-9_\-]{20,}|\bsk-[A-Za-z0-9_\-]{20,}|AIza[0-9A-Za-z_\-]{35}|xox[abprs]-[A-Za-z0-9\-]{10,})",
        false,
    ),
    ("bearer", r"(?i)\bbearer\s+([A-Za-z0-9._~+/=\-]{8,})", true),
    ("aws", r"(?:AKIA|ASIA)[0-9A-Z]{16}\b", false),
];

/// Removes secrets from a text.
#[derive(Debug, Clone)]
pub(crate) struct Redactor {
    /// Every exact secret, as one alternation, the longest first.
    secrets: Option<Regex>,
    /// Kind, pattern, and whether only its first group is removed.
    patterns: Vec<(String, Regex, bool)>,
    home: Option<String>,
}

impl Redactor {
    /// One for `rules`, with `secrets` the exact values to remove and
    /// `home` the job's user's home directory. A pattern of `rules` that is
    /// not a regular expression is an error (config load checks them).
    pub(crate) fn new(
        rules: &LogRules,
        secrets: Vec<String>,
        home: Option<String>,
    ) -> Result<Redactor, regex::Error> {
        let mut patterns = Vec::new();
        for (kind, pattern, by_group) in SHAPES {
            let regex = match *kind {
                "github" => GITHUB_TOKEN.clone(),
                _ => Regex::new(pattern)?,
            };
            patterns.push((kind.to_string(), regex, *by_group));
        }
        for pattern in &rules.remove {
            patterns.push(("pattern".to_string(), Regex::new(pattern)?, false));
        }
        // A tool's input is JSON, so a value is also looked for as it is
        // spelt inside a JSON string.
        let mut secrets: Vec<String> = secrets
            .into_iter()
            .filter(|s| !s.is_empty())
            .flat_map(|s| {
                let json = serde_json::to_string(&s).unwrap_or_default();
                let json = json[1..json.len().saturating_sub(1)].to_string();
                [s, json]
            })
            .filter(|s| !s.is_empty())
            .collect();
        // The longest first, so a value that holds another is removed whole
        // (an alternation takes the first that matches).
        secrets.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        secrets.dedup();
        let secrets = match secrets.is_empty() {
            true => None,
            false => Some(Regex::new(
                &secrets
                    .iter()
                    .map(|s| regex::escape(s))
                    .collect::<Vec<_>>()
                    .join("|"),
            )?),
        };
        let home = home
            .map(|h| h.trim_end_matches('/').to_string())
            .filter(|h| h.len() > 1);
        Ok(Redactor {
            secrets,
            patterns,
            home,
        })
    }

    /// `text` with every secret replaced by `[removed:<kind>]`, and how
    /// many were. The home directory becomes `~` and is not counted.
    ///
    /// Every kind is matched against `text` as it came, and the ranges are
    /// merged, so one removal cannot break the prefix another looks for: a
    /// short exact secret inside a token removes the whole token. A merged
    /// range is one removal, named for the widest range in it.
    pub(crate) fn remove(&self, text: &str) -> (String, u32) {
        self.remove_marked(text, None)
    }

    /// Output uses one marker, while session events retain their counted kinds.
    pub(crate) fn remove_output(&self, text: &str) -> String {
        self.remove_output_counted(text).0
    }

    /// The shared output removal, with the number of merged secret matches.
    pub(crate) fn remove_output_counted(&self, text: &str) -> (String, u32) {
        self.remove_marked(text, Some("[secret removed]"))
    }

    fn remove_marked(&self, text: &str, replacement: Option<&str>) -> (String, u32) {
        // Start, end and kind of each range to remove.
        let mut found: Vec<(usize, usize, &str)> = Vec::new();
        if let Some(secrets) = &self.secrets {
            found.extend(
                secrets
                    .find_iter(text)
                    .map(|m| (m.start(), m.end(), "secret")),
            );
        }
        for (kind, pattern, by_group) in &self.patterns {
            for caps in pattern.captures_iter(text) {
                if let Some(m) = caps.get(1).filter(|_| *by_group).or_else(|| caps.get(0)) {
                    found.push((m.start(), m.end(), kind));
                }
            }
        }
        // Earliest first; of two from one start, the wider.
        found.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        let mut merged: Vec<(usize, usize, &str)> = Vec::new();
        let mut widest = 0;
        for (start, end, kind) in found {
            match merged.last_mut() {
                Some(last) if start < last.1 => {
                    if end - start > widest {
                        widest = end - start;
                        last.2 = kind;
                    }
                    last.1 = last.1.max(end);
                }
                _ => {
                    widest = end - start;
                    merged.push((start, end, kind));
                }
            }
        }
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        for (start, end, kind) in &merged {
            out.push_str(&text[at..*start]);
            out.push_str(
                &replacement
                    .map(str::to_string)
                    .unwrap_or_else(|| marker(kind)),
            );
            at = *end;
        }
        out.push_str(&text[at..]);
        let removed = merged.len() as u32;
        if let Some(home) = &self.home {
            out = portable_home(&out, home);
        }
        (out, removed)
    }
}

fn marker(kind: &str) -> String {
    format!("[removed:{kind}]")
}

/// `text` with each `home` that ends at a path's end or a `/` written `~`.
fn portable_home(text: &str, home: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(home) {
        let after = &rest[at + home.len()..];
        let ends = after
            .chars()
            .next()
            .is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '-' || c == '.'));
        out.push_str(&rest[..at]);
        out.push_str(if ends { "~" } else { home });
        rest = after;
    }
    out.push_str(rest);
    out
}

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

/// Writes a run's events as lines of `events.jsonl`, each with its secrets
/// removed before it exists anywhere but in memory.
#[derive(Debug, Clone)]
pub(crate) struct Writer {
    redactor: Redactor,
    rules: LogRules,
    /// Markers left over the run so far.
    pub(crate) removed: u64,
}

impl Writer {
    pub(crate) fn new(redactor: Redactor, rules: LogRules) -> Writer {
        Writer {
            redactor,
            rules,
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
                let name = self.clean(name, &mut removed);
                let input = self.clean(input, &mut removed);
                let result = self.clean(result, &mut removed);
                let kept_input = cut_bytes(&input, self.rules.tool_input_max_bytes);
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
