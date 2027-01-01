//! Verify a historical Claude tool event against its already-redacted record.
//! The transcript and reconstructed input stay in memory on the job host.

use std::io::BufRead;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{LogRules, Redactor};
use crate::session_log::secret_values;

/// The stored, cut event against which the host may check a transcript.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct StoredTool {
    pub name: String,
    pub input: String,
    pub result: String,
    pub left_out: usize,
}

/// The only transcript-derived values allowed to leave the host.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Recovered {
    pub command: String,
    pub home: bool,
}

/// Compare the uncut reconstructed call after removing today's known secrets.
/// A mismatch never includes transcript text in its error.
pub(crate) fn verify(
    stored: &StoredTool,
    name: &str,
    input: &str,
    result: &str,
    redactor: &Redactor,
) -> Result<Recovered, &'static str> {
    if stored.name != name || stored.input.contains("[removed:") {
        return Err("the stored call is not usable for recovery");
    }
    let (clean_input, input_removed) = super::clean_tool_input(redactor, input);
    let (clean_result, _) = super::clean_tool_input(redactor, result);
    if input_removed != 0 || clean_input.contains("[removed:") {
        return Err("a secret was removed from the call");
    }
    if !clean_input.starts_with(&stored.input) || !clean_result.starts_with(&stored.result) {
        return Err("the transcript does not match the stored call");
    }
    let left = clean_input.len() - stored.input.len() + clean_result.len() - stored.result.len();
    if left != stored.left_out {
        return Err("the transcript has a different retained length");
    }
    let original: serde_json::Value =
        serde_json::from_str(input).map_err(|_| "the transcript input is not a command call")?;
    let cleaned: serde_json::Value = serde_json::from_str(&clean_input)
        .map_err(|_| "the transcript input is not a command call")?;
    let original = original
        .get("command")
        .and_then(serde_json::Value::as_str)
        .ok_or("the transcript input has no command")?;
    let command = cleaned
        .get("command")
        .and_then(serde_json::Value::as_str)
        .ok_or("the transcript input has no command")?;
    if !redactor.home_round_trips(original, command) {
        return Err("the home-directory replacement is ambiguous");
    }
    Ok(Recovered {
        command: command.to_string(),
        home: command != original,
    })
}

/// Find exactly one matching refused call in a Claude transcript. No raw
/// transcript content is returned on failure, including on I/O errors.
pub(crate) fn transcript(
    projects: &Path,
    session: &str,
    stored: &StoredTool,
    rules: &LogRules,
    secrets: Vec<String>,
) -> Result<Recovered, &'static str> {
    if session.len() != 36
        || !session.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
    {
        return Err("the job has no valid Claude session id");
    }
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;
    // Open every component relative to a held directory descriptor. A job
    // cannot exchange a project directory for a symlink between enumeration
    // and the transcript open.
    let root = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(projects)
        .map_err(|_| "the transcript is unavailable")?;
    let filename = std::ffi::CString::new(format!("{session}.jsonl"))
        .map_err(|_| "the transcript is unavailable")?;
    let mut files = Vec::new();
    for dir in std::fs::read_dir(projects).map_err(|_| "the transcript is unavailable")? {
        let dir = dir.map_err(|_| "the transcript is unavailable")?;
        let name = std::ffi::CString::new(dir.file_name().as_bytes())
            .map_err(|_| "the transcript is unavailable")?;
        // SAFETY: names are NUL-terminated and the held descriptor remains
        // open. Each successful open is immediately owned by a File.
        let fd = unsafe {
            libc::openat(
                root.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            continue;
        }
        let directory = unsafe { std::fs::File::from_raw_fd(fd) };
        let fd = unsafe {
            libc::openat(
                directory.as_raw_fd(),
                filename.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            )
        };
        if fd < 0 {
            continue;
        }
        let file = unsafe { std::fs::File::from_raw_fd(fd) };
        if file
            .metadata()
            .map_err(|_| "the transcript is unavailable")?
            .is_file()
        {
            files.push(file);
        }
    }
    if files.len() != 1 {
        return Err("the transcript is missing or ambiguous");
    }
    let file = files.pop().ok_or("the transcript is unavailable")?;
    let redactor = redactor(rules, secrets)?;
    let mut parser = harness::claude::Parser::new(false);
    let mut found = None;
    let mut mismatch = "no matching refused call was found";
    for line in std::io::BufReader::new(file).lines() {
        let line = line.map_err(|_| "the transcript could not be read")?;
        for event in parser.line(&line) {
            if let harness::Event::Tool {
                name,
                input,
                result,
                failed: true,
                ..
            } = event
            {
                if !super::is_guard_refusal(&result) {
                    continue;
                }
                match verify(stored, &name, &input, &result, &redactor) {
                    Ok(call) if found.is_none() => found = Some(call),
                    Ok(_) => return Err("more than one transcript call matches"),
                    Err(reason) => mismatch = reason,
                }
            }
        }
    }
    found.ok_or(mismatch)
}

/// Current host environment, repo patterns and yard's token shape are all
/// applied before comparing with an old record.
pub(crate) fn redactor(
    rules: &LogRules,
    mut secrets: Vec<String>,
) -> Result<Redactor, &'static str> {
    let mut rules = rules.clone();
    rules.remove.push(r"yard_[a-z]+_[a-z2-7]{52}".into());
    let env: Vec<_> = std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .collect();
    secrets.extend(secret_values(
        env.iter().map(|(k, v)| (k.as_str(), v.as_str())),
    ));
    Redactor::new(&rules, secrets, std::env::var("HOME").ok())
        .map_err(|_| "cannot initialize secret removal")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcript_recovers_auto_mode_refusal() {
        let root = crate::testing::TempDir::new("denial", "auto-mode");
        let dir = root.join("project");
        std::fs::create_dir(&dir).unwrap();
        let session = "12345678-1234-1234-1234-123456789abc";
        let command = format!("printf '%s' '{}'", "x".repeat(2200));
        let input = serde_json::json!({"command": command}).to_string();
        let result = "Permission for this action was denied by the Claude Code auto mode classifier. Reason: denied";
        let call = serde_json::json!({"type":"assistant","message":{"id":"m", "content":[{"type":"tool_use","id":"t", "name":"Bash", "input":{"command": command}}]}});
        let reply = serde_json::json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t","is_error":true,"content":result}]}});
        std::fs::write(
            dir.join(format!("{session}.jsonl")),
            format!("{call}\n{reply}\n"),
        )
        .unwrap();
        let stored = StoredTool {
            name: "Bash".into(),
            input: input[..2000].into(),
            result: result.into(),
            left_out: input.len() - 2000,
        };
        assert_eq!(
            transcript(root.path(), session, &stored, &LogRules::default(), vec![])
                .unwrap()
                .command,
            command
        );
    }

    #[test]
    fn transcript_recovers_only_matching_refusal_and_reports_missing_log() {
        let root = crate::testing::TempDir::new("denial", "transcript");
        let dir = root.join("project");
        std::fs::create_dir(&dir).unwrap();
        let session = "12345678-1234-1234-1234-123456789abc";
        let path = dir.join(format!("{session}.jsonl"));
        let command = format!("printf '%s' '{}'", "x".repeat(2200));
        let input = serde_json::json!({"command": command}).to_string();
        let call = serde_json::json!({"type":"assistant","message":{"id":"m", "content":[{"type":"tool_use","id":"t", "name":"Bash", "input":{"command": command}}]}});
        let reply = serde_json::json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t","is_error":true,"content":"The user doesn't want to proceed"}]}});
        std::fs::write(&path, format!("{call}\n{reply}\n")).unwrap();
        let stored = StoredTool {
            name: "Bash".into(),
            input: input[..2000].into(),
            result: "The user doesn't want to proceed".into(),
            left_out: input.len() - 2000,
        };
        assert_eq!(
            transcript(root.path(), session, &stored, &LogRules::default(), vec![])
                .unwrap()
                .command,
            command
        );

        // The old job knew a secret that today's host does not. The omitted
        // length must reject the transcript without returning that secret.
        let old_secret = "historic-credential-known-only-to-that-job";
        let unsafe_command = format!("{command}{old_secret}");
        let call = serde_json::json!({"type":"assistant","message":{"id":"m", "content":[{"type":"tool_use","id":"t", "name":"Bash", "input":{"command": unsafe_command}}]}});
        std::fs::write(&path, format!("{call}\n{reply}\n")).unwrap();
        let unsafe_input = serde_json::json!({"command": unsafe_command}).to_string();
        let old = Redactor::new(&LogRules::default(), vec![old_secret.into()], None).unwrap();
        let scrubbed = old.remove(&unsafe_input).0;
        let historical = StoredTool {
            name: "Bash".into(),
            input: scrubbed[..2000].into(),
            result: "The user doesn't want to proceed".into(),
            left_out: scrubbed.len() - 2000,
        };
        let reason = transcript(
            root.path(),
            session,
            &historical,
            &LogRules::default(),
            vec![],
        )
        .unwrap_err();
        assert_eq!(reason, "the transcript has a different retained length");
        assert!(!reason.contains(old_secret));
        assert!(
            !serde_json::to_string(&historical)
                .unwrap()
                .contains(old_secret)
        );
        std::fs::remove_file(path).unwrap();
        assert_eq!(
            transcript(root.path(), session, &stored, &LogRules::default(), vec![]),
            Err("the transcript is missing or ambiguous")
        );
    }

    #[test]
    fn old_secret_in_cut_part_cannot_be_recovered() {
        let old_secret = "historical-secret-not-known-now";
        let original = format!(
            "{{\"command\":\"echo {}{}\"}}",
            "a".repeat(2100),
            old_secret
        );
        let old = Redactor::new(&LogRules::default(), vec![old_secret.into()], None).unwrap();
        let current = Redactor::new(&LogRules::default(), vec![], None).unwrap();
        let logged = old.remove(&original).0;
        let stored = StoredTool {
            name: "shell".into(),
            input: logged[..2000].into(),
            result: "refused".into(),
            left_out: logged.len() - 2000,
        };
        assert_eq!(
            verify(&stored, "shell", &original, "refused", &current),
            Err("the transcript has a different retained length")
        );
        let safe = format!("{{\"command\":\"echo {}\"}}", "a".repeat(2100));
        let stored = StoredTool {
            input: safe[..2000].into(),
            left_out: safe.len() - 2000,
            ..stored
        };
        assert_eq!(
            verify(&stored, "shell", &safe, "refused", &current)
                .unwrap()
                .command,
            format!("echo {}", "a".repeat(2100))
        );
    }
}
