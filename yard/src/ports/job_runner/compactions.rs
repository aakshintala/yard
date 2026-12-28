//! Compactions a running or ended model job's session showed that a later
//! turn followed (`docs/design/roles.md`, section 10). The `SessionStart`
//! hook that puts state back runs before the session's first reply after a
//! compaction, so a compaction no turn has followed may still be waiting on
//! its hook; one a turn followed ran on without it unless `yard activation
//! restore` recorded it.

use serde_json::Value;

/// The compactions a `builtin` job's `events.jsonl` shows that a `usage`
/// event, a turn of the model, followed. A job that `ended` has no hook
/// still to run, so a compaction no turn followed counts too: the job ended
/// right after it, with nothing put back unless `restore` recorded it.
pub(crate) fn in_events(text: &str, ended: bool) -> u32 {
    count(
        text,
        |event| match event["kind"].as_str() {
            Some("compacted") => Line::Compaction,
            Some("usage") => Line::Turn,
            _ => Line::Other,
        },
        ended,
    )
}

enum Line {
    Compaction,
    Turn,
    Other,
}

fn count(text: &str, kind: impl Fn(&Value) -> Line, ended: bool) -> u32 {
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
    match ended {
        true => confirmed + waiting,
        false => confirmed,
    }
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
        assert_eq!(in_events(&events.join("\n"), false), 0);
        let more = format!("{}\n{}", events.join("\n"), r#"{"kind":"usage","input":1}"#);
        assert_eq!(in_events(&more, false), 1);
    }

    #[test]
    fn a_compaction_no_turn_followed_counts_once_the_job_ended() {
        let events = [
            r#"{"kind":"usage","input":1}"#,
            r#"{"kind":"compacted","before":9,"after":3}"#,
        ]
        .join("\n");
        assert_eq!(in_events(&events, true), 1);
    }
}
