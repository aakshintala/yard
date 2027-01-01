//! Shared pure secret removal and session-log rules. No configuration loading
//! or harness execution belongs here. Removal precedes truncation at callers.

use std::sync::LazyLock;

use aho_corasick::{AhoCorasick, AhoCorasickBuilder, MatchKind};
use regex::Regex;
use serde::{Deserialize, Serialize};

/// The default of `[session_log] tool_input_max_bytes`.
pub const TOOL_INPUT_MAX_BYTES: usize = 2_000;
/// The default of `[session_log] tool_result_max_lines`.
pub const TOOL_RESULT_MAX_LINES: usize = 20;
/// A tool result's kept lines are cut at this many bytes.
pub const TOOL_RESULT_MAX_BYTES: usize = 2_000;
/// The default of `[session_log] keep_days`.
pub const KEEP_DAYS: u64 = 90;

/// What a supervisor applies to the events it writes: `[session_log]` as
/// the order carries it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogRules {
    /// Regular expressions whose matches are removed, beside the built-in
    /// shapes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub remove: Vec<String>,
    #[serde(default = "default_input_max")]
    pub tool_input_max_bytes: usize,
    #[serde(default = "default_result_lines")]
    pub tool_result_max_lines: usize,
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
/// [`crate::values::redact`].
pub static GITHUB_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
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
pub struct Redactor {
    /// Every exact secret, matched leftmost and longest first.
    secrets: Option<AhoCorasick>,
    /// Kind, pattern, and whether only its first group is removed.
    patterns: Vec<(String, Regex, bool)>,
    home: Option<String>,
}

impl Redactor {
    /// One for `rules`, with `secrets` the exact values to remove and
    /// `home` the job's user's home directory. A pattern of `rules` that is
    /// not a regular expression is an error (config load checks them).
    pub fn new(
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
        // The matcher takes the longest of the values that start at one
        // place, so a value that holds another is removed whole. It has no
        // size limit a regular expression would have (t-3202).
        secrets.sort();
        secrets.dedup();
        let secrets = match secrets.is_empty() {
            true => None,
            false => Some(
                AhoCorasickBuilder::new()
                    .match_kind(MatchKind::LeftmostLongest)
                    .build(&secrets)
                    .map_err(|error| regex::Error::Syntax(format!("secret matcher: {error}")))?,
            ),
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

    /// Whether replacing each logged tilde with the job user's home reconstructs
    /// the original command, without retaining that home in the record.
    pub fn home_round_trips(&self, original: &str, logged: &str) -> bool {
        match &self.home {
            Some(home) => logged.replace('~', home) == original,
            None => !logged.contains('~') && logged == original,
        }
    }

    /// `text` with every secret replaced by `[removed:<kind>]`, and how
    /// many were. The home directory becomes `~` and is not counted.
    ///
    /// Every kind is matched against `text` as it came, and the ranges are
    /// merged, so one removal cannot break the prefix another looks for: a
    /// short exact secret inside a token removes the whole token. A merged
    /// range is one removal, named for the widest range in it.
    pub fn remove(&self, text: &str) -> (String, u32) {
        self.remove_marked(text, None)
    }

    /// Output uses one marker, while session events retain their counted kinds.
    pub fn remove_output(&self, text: &str) -> String {
        self.remove_output_counted(text).0
    }

    /// The shared output removal, with the number of merged secret matches.
    pub fn remove_output_counted(&self, text: &str) -> (String, u32) {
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
