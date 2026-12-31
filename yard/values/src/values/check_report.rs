//! Pure failed-check log summaries shared by reports and conductor checks.
use crate::values::scans::failed_scans;
/// What a check log alone names as failed: scans, format and lint, then compiler errors.
pub fn log_failures(log: &str) -> Vec<String> {
    named_in(log, Vec::new())
}
/// Adds distinct log failures to supplied test names, preserving discovery order.
pub fn named_in(log: &str, mut failures: Vec<String>) -> Vec<String> {
    for scan in failed_scans(log) {
        if !failures.contains(&scan) {
            failures.push(scan);
        }
    }
    for line in log.lines() {
        for failure in format_failure(line).into_iter().chain(lint_failure(line)) {
            if !failures.contains(&failure) {
                failures.push(failure);
            }
        }
    }
    // Compiler errors name a failure only when nothing else does.
    if failures.is_empty() {
        for failure in log.lines().filter_map(error_failure) {
            if !failures.contains(&failure) {
                failures.push(failure);
            }
        }
    }
    failures
}
/// A rustfmt failure keyed by file, not by its shifting line number.
pub fn format_failure(line: &str) -> Option<String> {
    let rest = line.trim().strip_prefix("Diff in ")?;
    let rest = rest.strip_suffix(':').unwrap_or(rest);
    let file = match rest.find(" at line ") {
        Some(at) => &rest[..at],
        None => match rest.rsplit_once(':') {
            Some((file, line)) if !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit()) => {
                file
            }
            _ => rest,
        },
    };
    (!file.is_empty()).then(|| format!("format:{file}"))
}
/// A compiler error keyed by message, excluding cargo summary lines.
pub fn error_failure(line: &str) -> Option<String> {
    let rest = line.strip_prefix("error")?;
    let rest = match rest.strip_prefix('[') {
        Some(code) => code.split_once("]: ")?.1,
        None => rest.strip_prefix(": ")?,
    };
    let summary = [
        "could not compile",
        "aborting due to",
        "test failed",
        "process didn't exit",
    ];
    let cargo_targets_summary = rest.split_once(' ').is_some_and(|(count, suffix)| {
        !count.is_empty()
            && count.bytes().all(|b| b.is_ascii_digit())
            && matches!(suffix, "target failed:" | "targets failed:")
    });
    (!rest.is_empty() && !cargo_targets_summary && !summary.iter().any(|s| rest.starts_with(s)))
        .then(|| format!("error:{}", rest.trim()))
}
/// A denied lint keyed by its canonical underscore name.
pub fn lint_failure(line: &str) -> Option<String> {
    let name = |text: &str| {
        text.chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':'))
            .collect::<String>()
            .replace('-', "_")
    };
    let clippy_link = line
        .split_once("rust-clippy/")
        .and_then(|(_, after)| after.split_once("/index.html#"))
        .map(|(_, lint)| lint);
    let lint = if let Some(after) = clippy_link {
        format!("clippy::{}", name(after))
    } else if let Some((_, after)) = line.split_once("`#[deny(")
        && line.contains(")]` on by default")
    {
        name(after)
    } else if let Some((_, after)) = line.split_once("`-D ")
        && line.contains("` implied by `-D warnings`")
    {
        name(after)
    } else {
        return None;
    };
    (!lint.is_empty() && lint != "clippy::").then(|| format!("lint:{lint}"))
}
