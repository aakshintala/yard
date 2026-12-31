//! What of a failed job's log goes in the `fix_ci` brief, and the file that
//! holds the whole of it (`docs/design/ci-throughput.md` section 3).
//! Edit it when what the brief keeps of a log changes.

use std::collections::BTreeSet;

use crate::ports::github::FailedLog;

/// The bytes of log excerpt a brief carries, over all its jobs.
const EXCERPTS_BYTES: usize = 50_000;
/// The least a job's excerpt may take, however many jobs failed.
const JOB_BYTES: usize = 2_000;
/// The longest line an excerpt keeps whole.
const LINE_BYTES: usize = 2_000;
/// The last lines of a log, always worth keeping.
const LAST_LINES: usize = 40;
/// The most the file of whole logs holds: what a host is sent.
const FILE_BYTES: usize = 16 << 20;

/// What the brief shows of each of `logs`, in order.
pub(super) fn excerpts(logs: &[FailedLog]) -> Vec<String> {
    let share = (EXCERPTS_BYTES / logs.len().max(1)).max(JOB_BYTES);
    logs.iter().map(|log| excerpt(&log.log, share)).collect()
}

/// The whole of each log under its job's name, and the jobs whose log does
/// not fit the file.
pub(super) fn file(logs: &[FailedLog]) -> (String, Vec<&str>) {
    let mut text = String::new();
    let mut missing = Vec::new();
    for FailedLog { job, log, .. } in logs.iter().filter(|log| !log.log.trim().is_empty()) {
        let part = format!("===== {job} =====\n{log}\n");
        match text.len() + part.len() <= FILE_BYTES {
            true => text.push_str(&part),
            false => missing.push(job.as_str()),
        }
    }
    (text, missing)
}

/// `log` whole when it fits `budget` bytes. Otherwise its surviving mutants,
/// every one of them, then, while they fit, its panics and assertions, its
/// failed tests, its last lines and its errors, in the log's own order.
fn excerpt(log: &str, budget: usize) -> String {
    if log.len() <= budget {
        return log.to_string();
    }
    let lines: Vec<&str> = log.lines().collect();
    let found = |words: &[&str], after: usize| -> Vec<usize> {
        lines
            .iter()
            .enumerate()
            .filter(|(_, line)| words.iter().any(|word| line.contains(word)))
            .flat_map(|(at, _)| at..(at + after + 1).min(lines.len()))
            .collect()
    };
    let wanted = [
        found(&["panicked at", "panicked:", "assertion"], 8),
        found(&["FAILED", "FAIL [", "TIMEOUT"], 0),
        (lines.len().saturating_sub(LAST_LINES)..lines.len()).collect(),
        found(&["error:", "error[", "failures:"], 4),
    ];
    let mut kept: BTreeSet<usize> = found(&["MISSED "], 0).into_iter().collect();
    let cost = |at: usize| lines[at].len().min(LINE_BYTES) + 1;
    let mut used: usize = kept.iter().map(|&at| cost(at)).sum();
    for at in wanted.into_iter().flatten() {
        if used + cost(at) <= budget && kept.insert(at) {
            used += cost(at);
        }
    }
    let mut text = String::new();
    let mut next = 0;
    for at in kept {
        if at > next {
            text.push_str(&format!("[... {} lines in the file ...]\n", at - next));
        }
        let line = lines[at];
        match line.len() > LINE_BYTES {
            true => {
                let cut = line.floor_char_boundary(LINE_BYTES);
                text.push_str(&line[..cut]);
                text.push_str(" [... line cut ...]\n");
            }
            false => {
                text.push_str(line);
                text.push('\n');
            }
        }
        next = at + 1;
    }
    if next < lines.len() {
        text.push_str(&format!(
            "[... {} lines in the file ...]\n",
            lines.len() - next
        ));
    }
    text
}
