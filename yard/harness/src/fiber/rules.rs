//! Standing rules installed for Fiber roles. Only these yard commands skip
//! Fiber's reviewer; Fiber still classifies the whole shell command first.

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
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
    install_with(home, &mut fresh_name, &mut || {})
}

/// A temporary name no other process uses now: the pid, then a counter.
fn fresh_name() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        ".yard-rules-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// `name` gives the next temporary name to try, and `written` runs once the
/// temporary file holds the rules, before the rename. A name already taken,
/// such as a crashed process's leftover with a reused pid, is skipped and
/// left as it is.
pub(super) fn install_with(
    home: &Path,
    name: &mut dyn FnMut() -> String,
    written: &mut dyn FnMut(),
) -> Result<(), String> {
    let target = home.join(".fiber/rules");
    let fail = |error: std::io::Error| {
        format!(
            "cannot install Fiber rules at {}: {error}",
            target.display()
        )
    };
    let (temp, mut file) = create_temp(home, name).map_err(fail)?;
    let result = file.write_all(content().as_bytes()).and_then(|()| {
        written();
        fs::rename(&temp, &target)
    });
    result.map_err(|error| {
        let _ = fs::remove_file(&temp);
        fail(error)
    })
}

/// Create a new file under the first free name `name` gives, in `home`.
fn create_temp(home: &Path, name: &mut dyn FnMut() -> String) -> std::io::Result<(PathBuf, File)> {
    const TRIES: usize = 16;
    let mut last = None;
    for _ in 0..TRIES {
        let path = home.join(name());
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => last = Some(error),
            Err(error) => return Err(error),
        }
    }
    Err(last.unwrap_or_else(|| ErrorKind::AlreadyExists.into()))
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
