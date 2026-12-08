//! Compactions a running or ended model job's session showed that a later
//! turn followed (`docs/design/roles.md`, section 10). The `SessionStart`
//! hook that puts state back runs before the session's first reply after a
//! compaction, so a compaction no turn has followed may still be waiting on
//! its hook; one a turn followed ran on without it unless `yard activation
//! restore` recorded it.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// The compactions a `builtin` job's `events.jsonl` shows that a `usage`
/// event, a turn of the model, followed.
pub fn in_events(text: &str) -> u32 {
    count(text, |event| match event["kind"].as_str() {
        Some("compacted") => Line::Compaction,
        Some("usage") => Line::Turn,
        _ => Line::Other,
    })
}

/// The compactions a Claude Code transcript shows that an assistant message
/// followed.
pub fn in_transcript(text: &str) -> u32 {
    count(text, |line| {
        match (line["type"].as_str(), line["subtype"].as_str()) {
            (Some("system"), Some("compact_boundary")) => Line::Compaction,
            (Some("assistant"), _) => Line::Turn,
            _ => Line::Other,
        }
    })
}

enum Line {
    Compaction,
    Turn,
    Other,
}

fn count(text: &str, kind: impl Fn(&Value) -> Line) -> u32 {
    let (mut confirmed, mut waiting) = (0, 0);
    for line in text.lines() {
        // A line that is not JSON, such as one still being written, is no
        // event.
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match kind(&value) {
            Line::Compaction => waiting += 1,
            Line::Turn => {
                confirmed += waiting;
                waiting = 0;
            }
            Line::Other => {}
        }
    }
    confirmed
}

/// The transcript Claude Code keeps for session `id`: under the
/// `projects` directory of its config directory, in the directory its
/// working directory names.
pub fn transcript(id: &str) -> Option<PathBuf> {
    if id.is_empty() || id.contains(['/', '\\']) || id.starts_with('.') {
        return None;
    }
    let home = match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => Path::new(&std::env::var_os("HOME")?).join(".claude"),
    };
    let name = format!("{id}.jsonl");
    fs::read_dir(home.join("projects"))
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path().join(&name))
        .find(|path| path.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_compaction_counts_once_a_turn_follows_it() {
        let events = [
            r#"{"kind":"usage","input":1}"#,
            r#"{"kind":"compacted","before":9,"after":3}"#,
        ];
        assert_eq!(in_events(&events.join("\n")), 0);
        let more = format!("{}\n{}", events.join("\n"), r#"{"kind":"usage","input":1}"#);
        assert_eq!(in_events(&more), 1);
        let transcript = [
            r#"{"type":"system","subtype":"compact_boundary"}"#,
            r#"{"type":"user","isCompactSummary":true}"#,
            r#"{"type":"assistant"}"#,
            r#"{"type":"system","subtype":"compact_boundary"}"#,
            "{not json",
        ];
        assert_eq!(in_transcript(&transcript.join("\n")), 1);
    }
}
