//! What of a failed job's log goes in the `fix_ci` brief, and the file that
//! holds the whole of it (`docs/design/ci-throughput.md` section 3).
//! Edit it when what the brief keeps of a log changes.

use std::collections::{BTreeMap, BTreeSet};

use crate::ports::github::FailedLog;

/// The bytes of log excerpt a brief carries, over all its jobs: their lines,
/// their headings and fences, and the markers of what is left out.
const EXCERPTS_BYTES: usize = 50_000;
/// The longest line of context an excerpt keeps whole.
const LINE_BYTES: usize = 2_000;
/// The least an assertion line is cut to, which only happens when the
/// assertions alone pass the limit. A cut line keeps both its ends.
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
const ASSERTION: usize = 0;
const MUTANT: usize = 1;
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
        let heads = [
            "panicked at",
            "panicked:",
            "assertion `",
            "assertion failed",
            "AssertionError",
        ];
        if !has(line, &heads) {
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
        assertion,
        found(&["MISSED "], 0),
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

/// One job's part of the brief.
fn section(job: &str, excerpt: &str) -> String {
    let output = match excerpt.trim().is_empty() {
        true => "(GitHub no longer has this log)",
        false => excerpt,
    };
    format!("\n### {job}\n\n```text\n{output}\n```\n")
}

/// The brief's part for each of `logs`, in order, in at most
/// [`EXCERPTS_BYTES`]. Every log is whole when all of them fit. Otherwise
/// lines are taken a kind at a time over all the logs: panics and assertions,
/// surviving mutants, the rest of the messages, failed tests, last lines and
/// errors. An assertion line is cut only when the assertions alone do not fit.
pub(super) fn sections(logs: &[FailedLog]) -> String {
    let heading = |log: &FailedLog| HEADING_BYTES + log.job.len();
    let whole: usize = logs.iter().map(|log| heading(log) + log.log.len()).sum();
    if whole <= EXCERPTS_BYTES {
        return logs.iter().map(|log| section(&log.job, &log.log)).collect();
    }
    let lines: Vec<Vec<&str>> = logs.iter().map(|log| log.log.lines().collect()).collect();
    let wanted: Vec<_> = lines.iter().map(|lines| wanted(lines)).collect();
    // The note of the jobs with no room.
    let mut used = HEADING_BYTES;
    // A log GitHub no longer has still takes its heading.
    let empty: Vec<bool> = logs
        .iter()
        .zip(&lines)
        .map(|(log, lines)| {
            let fits = lines.is_empty() && used + heading(log) <= EXCERPTS_BYTES;
            if fits {
                used += heading(log);
            }
            fits
        })
        .collect();
    let (mut count, mut bytes) = (0, used);
    for (at, kinds) in wanted.iter().enumerate() {
        let assertions: BTreeSet<usize> = kinds[ASSERTION].iter().copied().collect();
        if !assertions.is_empty() {
            bytes += heading(&logs[at]) + MARKER_BYTES;
        }
        count += assertions.len();
        bytes += assertions
            .iter()
            .map(|&line| lines[at][line].len() + 1 + MARKER_BYTES)
            .sum::<usize>();
    }
    let assertion_bytes = match bytes <= EXCERPTS_BYTES {
        true => usize::MAX,
        false => (EXCERPTS_BYTES / 2 / count.max(1)).max(ASSERTION_LEAST),
    };
    let mut kept: Vec<BTreeMap<usize, String>> = vec![BTreeMap::new(); logs.len()];
    for kind in 0..KINDS {
        let most = match kind {
            ASSERTION => assertion_bytes,
            MESSAGE => usize::MAX,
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
                    cost += heading(&logs[log]) + MARKER_BYTES;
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
    let mut text = String::new();
    let mut no_room = 0;
    for (at, kept) in kept.into_iter().enumerate() {
        if kept.is_empty() {
            match empty[at] {
                true => text.push_str(&section(&logs[at].job, "")),
                false => no_room += 1,
            }
            continue;
        }
        let lost = wanted[at][MUTANT]
            .iter()
            .filter(|line| !kept.contains_key(line))
            .count();
        let mut excerpt = String::new();
        let mut next = 0;
        for (line_at, line) in kept {
            if line_at > next {
                let left = line_at - next;
                excerpt.push_str(&format!("[... {left} lines in the file ...]\n"));
            }
            excerpt.push_str(&line);
            excerpt.push('\n');
            next = line_at + 1;
        }
        if next < lines[at].len() {
            let left = lines[at].len() - next;
            excerpt.push_str(&format!("[... {left} lines in the file ...]\n"));
        }
        if lost > 0 {
            excerpt.push_str(&format!("[... {lost} MISSED lines only in the file ...]\n"));
        }
        text.push_str(&section(&logs[at].job, &excerpt));
    }
    if no_room > 0 {
        text.push_str(&format!(
            "\nNo part of {no_room} more jobs' logs fits here: read them in the file.\n"
        ));
    }
    text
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

    fn jobs(count: usize, text: &str) -> Vec<FailedLog> {
        (0..count)
            .map(|job| log(&format!("j{job}"), text.to_string()))
            .collect()
    }

    #[test]
    fn a_long_assertion_is_whole_after_long_context_and_mutants() {
        let context = format!("{}\n", "x".repeat(1_900)).repeat(5);
        let mutants = "MISSED src/a.rs:1: replace f\n".repeat(3_000);
        let noise = "noise\n".repeat(2_000);
        let assertion = format!(
            "expected {}MIDDLE{} got blue",
            "y".repeat(10_000),
            "z".repeat(10_000)
        );
        let text = format!(
            "{mutants}panicked at a.rs:1:1:\nfirst\n{context}{noise}\
             panicked at b.rs:2:2:\n{assertion}\n{noise}"
        );
        let brief = sections(&jobs(1, &text));
        assert!(brief.contains(&assertion));
        assert!(brief.len() <= 50_000, "{}", brief.len());
    }

    #[test]
    fn many_jobs_stay_within_the_limit_with_their_headings() {
        let mutants: String = (0..2_000)
            .map(|at| format!("MISSED src/a.rs:{at}: replace f\n"))
            .collect();
        // The second set's logs are exactly 50,000 bytes before any heading.
        for text in [mutants, "a".repeat(500), String::new()] {
            let brief = sections(&jobs(1_000, &text));
            assert!(brief.len() <= 50_000, "{}", brief.len());
            let brief = sections(&jobs(100, &text));
            assert!(brief.len() <= 50_000, "{}", brief.len());
        }
    }
}
