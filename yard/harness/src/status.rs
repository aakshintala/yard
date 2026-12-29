//! The status instruction added to every prompt, and the reading of the
//! final `STATUS:` line.
//!
//! Copied from aakshintala/delegate `src/output.rs` (`derive_status`,
//! `status_line`) and `src/status_instruction.txt` at commit
//! d49f502d038d0eb01c0abac6388e2f7387591f8e.

/// Appended after a blank line to the prompt of a run that reports through
/// a final `STATUS:` line.
pub const INSTRUCTION: &str = include_str!("status_instruction.txt");

/// The statuses a final `STATUS:` line may give.
pub(crate) const STATUSES: [&str; 5] = [
    "DONE",
    "DONE_WITH_CONCERNS",
    "BLOCKED",
    "NEEDS_CONTEXT",
    "ERROR",
];

/// The prompt the harness is given: the brief, a blank line, the instruction.
pub fn with_instruction(prompt: &str) -> String {
    format!("{}\n\n{}", prompt.trim_end(), INSTRUCTION.trim_end())
}

/// `prompt` with the instruction when `status`, else as it is.
pub fn prompt(prompt: &str, status: bool) -> String {
    match status {
        true => with_instruction(prompt),
        false => prompt.to_string(),
    }
}

/// The status of a finished run: the last non-blank line when it is
/// `STATUS: <one of STATUSES>`; otherwise DONE when the harness reported no
/// error and exited cleanly; otherwise ERROR.
pub fn derive(text: &str, is_error: Option<bool>, clean_exit: bool) -> &'static str {
    let last = text
        .split('\n')
        .rfind(|line| !line.trim().is_empty())
        .unwrap_or("")
        .trim_end_matches('\r');
    if let Some(token) = status_line(last)
        && let Some(s) = STATUSES.iter().find(|s| **s == token)
    {
        return s;
    }
    if is_error == Some(false) && clean_exit {
        return "DONE";
    }
    "ERROR"
}

/// `/^STATUS:\s*([A-Z_]+)\s*$/`
fn status_line(last: &str) -> Option<&str> {
    let token = last
        .strip_prefix("STATUS:")?
        .trim_start_matches([' ', '\t'])
        .trim_end();
    (!token.is_empty() && token.chars().all(|c| c.is_ascii_uppercase() || c == '_'))
        .then_some(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_status_line_wins() {
        assert_eq!(
            derive("work\nSTATUS: BLOCKED", Some(false), true),
            "BLOCKED"
        );
        assert_eq!(
            derive("q?\nSTATUS: NEEDS_CONTEXT\n\n", Some(false), true),
            "NEEDS_CONTEXT"
        );
        assert_eq!(derive("x\r\nSTATUS: DONE\r\n", Some(true), false), "DONE");
    }

    #[test]
    fn no_status_line_falls_back_on_the_error_and_the_exit() {
        assert_eq!(derive("done", Some(false), true), "DONE");
        assert_eq!(derive("done", Some(false), false), "ERROR");
        assert_eq!(derive("done", None, true), "ERROR");
        assert_eq!(derive("STATUS: MAYBE", Some(true), true), "ERROR");
        assert_eq!(derive("STATUS: done", Some(false), true), "DONE");
    }

    #[test]
    fn the_instruction_follows_the_prompt() {
        let p = with_instruction("do it\n");
        assert!(p.starts_with("do it\n\nEnd your final message"));
        assert!(p.ends_with("STATUS: NEEDS_CONTEXT."));
        assert_eq!(prompt("do it\n", true), p);
        assert_eq!(prompt("do it\n", false), "do it\n");
    }
}
