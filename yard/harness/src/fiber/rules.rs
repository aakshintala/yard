//! Standing rules installed for Fiber roles. Only these yard commands skip
//! Fiber's reviewer; Fiber still classifies the whole shell command first.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

const COMMANDS: &[&str] = &[
    "post",
    "read",
    "react",
    "topic",
    "work",
    "resolve",
    "ticket",
    "note",
    "answer",
    "park",
    "unpark",
    "settle",
    "finding",
    "decision",
    "approve",
    "commitment",
    "journal",
    "lesson",
    "entry",
    "report",
    "shelf",
    "card",
    "page",
    "activation",
    "session list",
    "session show",
    "session search",
    "job show",
    "job wait",
    "status",
    "waits",
    "stats",
    "search",
    "query",
    "find",
    "guide",
    "skill",
    "help",
];

pub(super) fn content() -> String {
    COMMANDS
        .iter()
        .map(|command| {
            format!("{{\"decision\":\"allow\",\"tool\":\"shell\",\"prefix\":\"yard {command}\"}}\n")
        })
        .collect()
}

/// Replace the complete file: Fiber reads it on every decision. The temporary
/// file sits beside `.fiber`, not in it, so a start's home check never sees it.
pub(super) fn install(home: &Path) -> Result<(), String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let target = home.join(".fiber/rules");
    let temp = home.join(format!(
        ".yard-rules-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(content().as_bytes())?;
        fs::rename(&temp, &target)
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&temp);
        return Err(format!(
            "cannot install Fiber rules at {}: {error}",
            target.display()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_ticket_commands_have_allow_rules() {
        let rules = content();
        let prefixes: Vec<String> = rules
            .lines()
            .map(|line| {
                let value: serde_json::Value = serde_json::from_str(line).unwrap();
                assert_eq!(value["decision"], "allow");
                assert_eq!(value["tool"], "shell");
                value["prefix"].as_str().unwrap().to_string()
            })
            .collect();
        let expected = [
            "post",
            "read",
            "react",
            "topic",
            "work",
            "resolve",
            "ticket",
            "note",
            "answer",
            "park",
            "unpark",
            "settle",
            "finding",
            "decision",
            "approve",
            "commitment",
            "journal",
            "lesson",
            "entry",
            "report",
            "shelf",
            "card",
            "page",
            "activation",
            "session list",
            "session show",
            "session search",
            "job show",
            "job wait",
            "status",
            "waits",
            "stats",
            "search",
            "query",
            "find",
            "guide",
            "skill",
            "help",
        ];
        assert_eq!(prefixes, expected.map(|command| format!("yard {command}")));
        for command in [
            "gh",
            "slot run",
            "job run",
            "gh-token",
            "credential",
            "file get",
            "job output",
            "deploy",
            "tools",
            "restart",
            "host",
            "token",
            "owner",
            "config",
            "set",
            "caps",
            "pause",
            "resume",
            "backup",
            "import",
            "export",
        ] {
            let input = format!("yard {command}");
            assert!(
                !prefixes.iter().any(|prefix| input == *prefix
                    || input
                        .strip_prefix(prefix)
                        .is_some_and(|rest| rest.starts_with(' '))),
                "{input}"
            );
        }
    }
}
