//! What of a failed job's log goes in the `fix_ci` brief, and the file that
//! holds the whole of it (`docs/design/ci-throughput.md` section 3).
//! Edit it when what the brief keeps of a log changes.

use std::collections::BTreeMap;

use crate::ports::github::FailedLog;

/// The bytes of log excerpt a brief carries, over all its jobs: their lines,
/// their headings and the markers of what is left out.
const EXCERPTS_BYTES: usize = 50_000;
/// The longest line of context an excerpt keeps whole.
const LINE_BYTES: usize = 2_000;
/// The longest line of an assertion it keeps whole, and the least such a line
/// is cut to when there are many. A cut line keeps both its ends.
const ASSERTION_BYTES: usize = 8_000;
const ASSERTION_LEAST: usize = 300;
/// The last lines of a log, always worth keeping.
const LAST_LINES: usize = 40;
/// What a marker of left-out lines costs, and a job's heading beside its name.
const MARKER_BYTES: usize = 48;
const HEADING_BYTES: usize = 128;
/// The most the file of whole logs holds: what a host is sent.
const FILE_BYTES: usize = 16 << 20;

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

/// The kinds of line an excerpt keeps, the first the most wanted.
const MUTANT: usize = 0;
const ASSERTION: usize = 1;
const MESSAGE: usize = 2;
const KINDS: usize = 6;

/// The lines of one log worth keeping, by kind, each kind in the order it is
/// to be taken.
fn wanted(lines: &[&str]) -> [Vec<usize>; KINDS] {
    let has = |line: &str, words: &[&str]| words.iter().any(|word| line.contains(word));
    let found = |words: &[&str], after: usize| -> Vec<usize> {
        (0..lines.len())
            .filter(|&at| has(lines[at], words))
            .flat_map(|at| at..(at + after + 1).min(lines.len()))
            .collect()
    };
    let (mut assertion, mut message) = (Vec::new(), Vec::new());
    for (at, line) in lines.iter().enumerate() {
        if !has(
            line,
            &["panicked at", "panicked:", "assertion", "AssertionError"],
        ) {
            continue;
        }
        assertion.push(at);
        // What it says: the next line, and the compared values.
        for (after, next) in lines.iter().enumerate().skip(at + 1).take(8) {
            if next.trim().is_empty() || has(next, &["note: ", "stack backtrace"]) {
                break;
            }
            match after == at + 1 || has(next, &["left:", "right:"]) {
                true => assertion.push(after),
                false => message.push(after),
            }
        }
    }
    [
        found(&["MISSED "], 0),
        assertion,
        message,
        found(&["FAILED", "FAIL [", "TIMEOUT"], 0),
        (lines.len().saturating_sub(LAST_LINES)..lines.len())
            .rev()
            .collect(),
        found(&["error:", "error[", "failures:"], 4),
    ]
}

/// `line` cut to about `most` bytes, keeping both ends.
fn cut(line: &str, most: usize) -> String {
    if line.len() <= most {
        return line.to_string();
    }
    let head = line.floor_char_boundary(most / 2);
    let tail = line.ceil_char_boundary(line.len() - most / 2);
    format!("{} [... line cut ...] {}", &line[..head], &line[tail..])
}

/// What the brief shows of each of `logs`, in order: every log whole when all
/// of them fit. Otherwise lines are taken a kind at a time over all the logs,
/// so no job's context is kept before another's assertion: surviving mutants,
/// panics and assertions, the rest of their messages, failed tests, last
/// lines and errors. `None` for a log none of whose lines fit.
pub(super) fn excerpts(logs: &[FailedLog]) -> Vec<Option<String>> {
    if logs.iter().map(|log| log.log.len()).sum::<usize>() <= EXCERPTS_BYTES {
        return logs.iter().map(|log| Some(log.log.clone())).collect();
    }
    let lines: Vec<Vec<&str>> = logs.iter().map(|log| log.log.lines().collect()).collect();
    let wanted: Vec<_> = lines.iter().map(|lines| wanted(lines)).collect();
    let assertions: usize = wanted.iter().map(|kinds| kinds[ASSERTION].len()).sum();
    let assertion_bytes =
        (EXCERPTS_BYTES / 2 / assertions.max(1)).clamp(ASSERTION_LEAST, ASSERTION_BYTES);
    let mut kept: Vec<BTreeMap<usize, String>> = vec![BTreeMap::new(); logs.len()];
    let mut used = 0;
    for kind in 0..KINDS {
        let most = match kind {
            ASSERTION | MESSAGE => assertion_bytes,
            _ => LINE_BYTES,
        };
        // Each log's next line in turn, so none takes a kind's whole room.
        let longest = wanted.iter().map(|kinds| kinds[kind].len()).max();
        for turn in 0..longest.unwrap_or(0) {
            for (log, kinds) in wanted.iter().enumerate() {
                let Some(&at) = kinds[kind].get(turn) else {
                    continue;
                };
                if kept[log].contains_key(&at) {
                    continue;
                }
                let line = cut(lines[log][at], most);
                let mut cost = line.len() + 1;
                if kept[log].is_empty() {
                    cost += HEADING_BYTES + logs[log].job.len() + MARKER_BYTES;
                }
                if at == 0 || !kept[log].contains_key(&(at - 1)) {
                    cost += MARKER_BYTES;
                }
                if used + cost <= EXCERPTS_BYTES {
                    used += cost;
                    kept[log].insert(at, line);
                }
            }
        }
    }
    kept.into_iter()
        .zip(lines)
        .zip(wanted)
        .map(|((kept, lines), wanted)| {
            if lines.is_empty() {
                return Some(String::new());
            }
            if kept.is_empty() {
                return None;
            }
            let lost = wanted[MUTANT]
                .iter()
                .filter(|at| !kept.contains_key(at))
                .count();
            let mut text = String::new();
            let mut next = 0;
            for (at, line) in kept {
                if at > next {
                    text.push_str(&format!("[... {} lines in the file ...]\n", at - next));
                }
                text.push_str(&line);
                text.push('\n');
                next = at + 1;
            }
            if next < lines.len() {
                let left = lines.len() - next;
                text.push_str(&format!("[... {left} lines in the file ...]\n"));
            }
            if lost > 0 {
                text.push_str(&format!("[... {lost} MISSED lines only in the file ...]\n"));
            }
            Some(text)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log(job: &str, log: String) -> FailedLog {
        FailedLog {
            run_unfinished: false,
            run: 0,
            workflow: String::new(),
            job: job.to_string(),
            log,
        }
    }

    #[test]
    fn a_later_assertion_is_kept_before_an_earlier_panics_context() {
        let long = "x".repeat(1_900);
        let early = format!(
            "panicked at a.rs:1:1:\nfirst\n{}",
            format!("{long}\n").repeat(5)
        );
        let middle = "noise\n".repeat(2_000);
        let text = format!(
            "{early}{middle}panicked at b.rs:2:2:\nexpected {} got blue\n{middle}",
            "y".repeat(5_000)
        );
        let logs: Vec<_> = (0..6)
            .map(|job| log(&format!("j{job}"), text.clone()))
            .collect();
        for excerpt in excerpts(&logs) {
            let excerpt = excerpt.unwrap();
            assert!(excerpt.contains("expected yyy"), "{excerpt}");
            assert!(excerpt.contains("yyy got blue"), "{excerpt}");
        }
    }

    #[test]
    fn many_jobs_and_mutants_stay_within_the_limit() {
        let text: String = (0..2_000)
            .map(|at| format!("MISSED src/a.rs:{at}: replace f\n"))
            .collect();
        let logs: Vec<_> = (0..100)
            .map(|job| log(&format!("j{job}"), text.clone()))
            .collect();
        let excerpts: Vec<_> = excerpts(&logs).into_iter().flatten().collect();
        let bytes: usize = excerpts.iter().map(String::len).sum();
        assert!(bytes <= 50_000, "{bytes}");
        assert!(excerpts[0].contains("MISSED lines only in the file"));
    }
}
