//! A failed local check that no merge of main can fix (t-1226;
//! `docs/contracts.md`, the failed local check on a stale branch): a failed
//! check merges main and runs again once per main head, so a failure that
//! repeats on that merge, or a format or lint failure, which no merge or
//! rerun fixes, goes to the repair with no merge of main, and a moving main
//! never keeps a deterministic failure from it. So does the third failure in
//! a row that names nothing (t-1531; `docs/design/pipeline.md`, section 1).
//!
//! Holds: what failed in a local check, as the merge of main it made
//! records it, and whether a failure is a repeat of the one merged onto or
//! one no merge can fix.
//!
//! Edit it for: What counts as the same local check failure, or as a
//! format or lint failure.

use crate::conductor::position::UNNAMED_CHECK;
use crate::ports::job_runner::scans::{SCAN, failed_scans};

use super::*;

/// How many failures in a row that name nothing send the last to the repair.
const UNNAMED_LIMIT: u32 = 3;

/// What failed in a local check: each failed test and test still running
/// at a timeout, `format:<file>` for each file the formatter's check
/// (rustfmt's `Diff in <file>`) says differs, and `lint:<lint>` for each
/// lint denied as an error (clippy's, or rustc's under `-D warnings`), and
/// `error:<message>` for each compiler error, and `scan:<name>` for each scan
/// the log names as failed. A check that names none of
/// those is `timeout` when killed at its timeout, else `check`; those two
/// name nothing, so they never make a repeat.
pub(super) fn check_failures(output: &JobOutput, log: &str) -> Vec<String> {
    let mut failures = named_in(log, suspects(output));
    if failures.is_empty() {
        let timed_out = matches!(output,
            JobOutput::Check { exit, .. } if CheckEnd::of(exit) == CheckEnd::TimedOut);
        failures.push(if timed_out { "timeout" } else { UNNAMED_CHECK }.to_string());
    }
    failures
}

/// What a check's log alone names as failed, as [`check_failures`] names it.
pub fn log_failures(log: &str) -> Vec<String> {
    named_in(log, Vec::new())
}

/// `failures` and what `log` names besides.
fn named_in(log: &str, mut failures: Vec<String>) -> Vec<String> {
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

/// Whether every failed test has its own matching output, without a compiler
/// error or an unfinished test. Output not attributed to a test proves nothing.
pub(super) fn local_fix_first(
    output: &JobOutput,
    log: &str,
    patterns: &crate::ports::github::FailedTestPattern,
) -> bool {
    let JobOutput::Check {
        failed,
        running,
        failed_on_base,
        base_timed_out,
        exit,
        ..
    } = output
    else {
        return false;
    };
    if failed.is_empty()
        || !running.is_empty()
        || *base_timed_out
        || CheckEnd::of(exit) != CheckEnd::Failed
        || failed.iter().any(|name| failed_on_base.contains(name))
        || !failed_scans(log).is_empty()
        || log.lines().any(|line| {
            error_failure(line).is_some()
                || line.starts_with("error: could not compile")
                || format_failure(line).is_some()
                || lint_failure(line).is_some()
        })
    {
        return false;
    }
    let mut current: Option<&str> = None;
    let mut matched = Vec::new();
    for line in log.lines() {
        if line.starts_with("test result:")
            || line == "failures:"
            || line.starts_with("local-check:")
        {
            current = None;
        }
        if let Some(header) = line
            .strip_prefix("---- ")
            .and_then(|s| s.strip_suffix(" ----"))
        {
            current = header
                .strip_suffix(" stdout")
                .or_else(|| header.strip_suffix(" stderr"));
            continue;
        }
        if let Some(name) = current
            && failed.iter().any(|test| test == name)
            && !patterns.failed_tests(line).is_empty()
            && !matched.contains(&name)
        {
            matched.push(name);
        }
    }
    failed.iter().all(|name| matched.contains(&name.as_str()))
}

/// Whether `failures` hold a format or lint failure: the change's own
/// text, which neither a merge of main nor a rerun changes.
pub(super) fn no_merge_fixes(failures: &[String]) -> bool {
    failures
        .iter()
        .any(|failure| failure.starts_with("format:") || failure.starts_with("lint:"))
}

/// The failures of `now`, a local check on `commit`, that also failed on
/// the head the merge of main `commit` is was made onto: empty when
/// `commit` is no such merge.
pub(super) fn repeated(facts: &Facts, commit: &CommitSha, now: &[String]) -> Vec<String> {
    match &facts.check_merged_failure {
        Some((merge, before)) if merge == commit => now
            .iter()
            .filter(|failure| !matches!(failure.as_str(), UNNAMED_CHECK | "timeout"))
            .filter(|failure| before.contains(failure))
            .cloned()
            .collect(),
        _ => Vec::new(),
    }
}

/// Whether `failures` names what failed.
pub(super) fn is_named(failures: &[String]) -> bool {
    failures
        .iter()
        .any(|failure| !matches!(failure.as_str(), UNNAMED_CHECK | "timeout"))
}

/// Whether `now` names nothing and so did the failures before it, up to
/// [`UNNAMED_LIMIT`] in a row on the ticket: it goes to the repair.
pub(super) fn unnamed_too_often(facts: &Facts, now: &[String]) -> bool {
    matches!(now, [only] if only == UNNAMED_CHECK) && facts.unnamed_checks + 1 >= UNNAMED_LIMIT
}

/// Whether a scan failed and the base fails everything that did: main's
/// failure, which the branch is not repaired for.
pub(super) fn main_fails_the_scan(output: &JobOutput) -> bool {
    let JobOutput::Check { failed_on_base, .. } = output else {
        return false;
    };
    let suspects = suspects(output);
    suspects.iter().any(|name| name.starts_with(SCAN))
        && suspects.iter().all(|name| failed_on_base.contains(name))
}

/// `format:<file>` for rustfmt's `Diff in <file>:<line>:` (or, from an
/// older rustfmt, `Diff in <file> at line <line>:`). The line is left out:
/// a merge of main moves it.
fn format_failure(line: &str) -> Option<String> {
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

/// `error:<message>` for a compiler error line (`error[E0425]: cannot find
/// ...`), so a different compile error after a merge is a different failure.
/// The summary lines cargo adds to every failure name nothing.
fn error_failure(line: &str) -> Option<String> {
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

/// `lint:<lint>` for a lint denied as an error: clippy's link to its lint
/// (`.../rust-clippy/<version>/index.html#<lint>`, `<version>` being
/// `master`, `stable` or `rust-1.99.0`), its `#[deny(<lint>)]` on by
/// default, or `-D <lint>` implied by `-D warnings`. A lint's name is
/// written with underscores and clippy's with its `clippy::` path, so one
/// lint read from two lines is one failure.
fn lint_failure(line: &str) -> Option<String> {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn failed_check(failed: &[&str], exit: &str) -> JobOutput {
        JobOutput::Check {
            failed: failed.iter().map(|test| test.to_string()).collect(),
            failed_on_base: Vec::new(),
            exit: exit.to_string(),
            flaky: Vec::new(),
            running: Vec::new(),
            base_timed_out: false,
            token_lost: false,
            test_report: None,
        }
    }

    #[test]
    fn local_pattern_requires_each_tests_own_output_and_no_compile_error() {
        let patterns = crate::ports::github::TestPatterns::Many(vec![
            "(differs from .*/app/screens/.*; run with UPDATE_SCREENS=1)".into(),
            "(the phone layout changed at line [0-9]+)".into(),
        ])
        .compile()
        .unwrap();
        let output = failed_check(&["a", "b"], "exit 101");
        let log = "---- a stdout ----\ncard differs from /repo/app/screens/card.txt; run with UPDATE_SCREENS=1\n---- b stdout ----\nthe phone layout changed at line 12\n";
        assert!(local_fix_first(&output, log, &patterns));
        for summary in ["error: 1 target failed:", "error: 2 targets failed:"] {
            assert!(local_fix_first(
                &output,
                &format!("{log}\n{summary}\n"),
                &patterns
            ));
        }
        assert!(!local_fix_first(
            &output,
            &format!("{log}\nerror: targets failed: unexpectedly\n"),
            &patterns
        ));
        assert!(!local_fix_first(
            &output,
            &log.replace("---- b stdout ----", "---- a stdout ----"),
            &patterns
        ));
        assert!(!local_fix_first(
            &output,
            &format!("{log}\nerror[E0001]: compilation failed\n"),
            &patterns
        ));
        assert!(!local_fix_first(
            &output,
            &format!("{log}\nerror: could not compile app\n"),
            &patterns
        ));
        assert!(!local_fix_first(
            &output,
            "---- a stdout ----\ncard differs from /repo/app/screens/card.txt; run with UPDATE_SCREENS=1\ntest result: FAILED\nthe phone layout changed at line 12\n",
            &patterns
        ));
        assert!(!local_fix_first(
            &failed_check(&["a"], "timeout"),
            log,
            &patterns
        ));
    }

    /// t-1194's failure: one rustfmt diff, every test passing. It is a
    /// format failure, named by its file and not its line, so the same diff
    /// moved by a merge of main is the same failure.
    #[test]
    fn a_rustfmt_diff_is_a_format_failure_of_its_file() {
        let log = "local-check: fmt: cargo fmt --check\n\
                   Diff in /lane/yard/src/service/console/tests/threads.rs:2946:\n \
                   }\n\
                   local-check: fmt failed 2s\n";
        let first = check_failures(&failed_check(&[], "exit 1"), log);
        assert_eq!(
            first,
            ["format:/lane/yard/src/service/console/tests/threads.rs"]
        );
        assert!(no_merge_fixes(&first));
        let moved = log.replace(":2946:", ":2961:");
        assert_eq!(check_failures(&failed_check(&[], "exit 1"), &moved), first);
        let older = "Diff in /lane/src/lib.rs at line 12:\n";
        assert_eq!(
            check_failures(&failed_check(&[], "exit 1"), older),
            ["format:/lane/src/lib.rs"]
        );
    }

    #[test]
    fn a_versioned_clippy_link_is_a_lint_failure() {
        let log = "= help: for further information visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#unwrap_used";
        let failures = check_failures(&failed_check(&[], "exit 101"), log);
        assert_eq!(failures, ["lint:clippy::unwrap_used"]);
        assert!(no_merge_fixes(&failures));
        let stable = log.replace("rust-1.99.0", "stable");
        assert_eq!(
            lint_failure(&stable).as_deref(),
            Some("lint:clippy::unwrap_used")
        );
    }

    /// A clippy link with no lint after `#`, or no `/index.html#` after its
    /// version, names nothing.
    #[test]
    fn a_clippy_link_without_a_lint_names_nothing() {
        let no_lint =
            "= help: visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/index.html#";
        let no_index = "= help: visit https://rust-lang.github.io/rust-clippy/rust-1.99.0/lints.html#unwrap_used";
        assert_eq!(lint_failure(no_lint), None);
        assert_eq!(lint_failure(no_index), None);
    }

    /// A clippy lint, or rustc's lint under `-D warnings`, is a lint
    /// failure, one per lint however many lines name it.
    #[test]
    fn a_denied_lint_is_a_lint_failure() {
        let log = "error: this expression creates a reference which is immediately dereferenced\n  \
                   --> src/lib.rs:3:9\n   \
                   = help: for further information visit https://rust-lang.github.io/rust-clippy/master/index.html#needless_borrow\n   \
                   = note: `-D clippy::needless-borrow` implied by `-D warnings`\n\
                   error: unused import: `std::fs`\n   \
                   = note: `-D unused-imports` implied by `-D warnings`\n\
                   error: this looks like an `else if`\n   \
                   = note: `#[deny(clippy::suspicious_else_formatting)]` on by default\n";
        let failures = check_failures(&failed_check(&[], "exit 101"), log);
        assert_eq!(
            failures,
            [
                "lint:clippy::needless_borrow",
                "lint:unused_imports",
                "lint:clippy::suspicious_else_formatting"
            ]
        );
        assert!(no_merge_fixes(&failures));
    }

    /// Failed tests are named as the check named them; a check that names
    /// nothing is `check`, or `timeout` when killed at its timeout. None of
    /// those is a format or lint failure.
    #[test]
    fn tests_or_the_check_itself_are_no_format_or_lint_failure() {
        let tests = check_failures(&failed_check(&["a::one", "b::two"], "exit 101"), "");
        assert_eq!(tests, ["a::one", "b::two"]);
        assert!(!no_merge_fixes(&tests));
        let bare = check_failures(&failed_check(&[], "exit 1"), "error[E0425]: not found\n");
        assert_eq!(bare, ["error:not found"]);
        assert!(!no_merge_fixes(&bare));
        let unnamed = check_failures(&failed_check(&[], "exit 1"), "boom\n");
        assert_eq!(unnamed, ["check"]);
        let merge = CommitSha("m1".to_string());
        let facts = Facts {
            check_merged_failure: Some((merge.clone(), unnamed.clone())),
            ..Facts::default()
        };
        assert!(repeated(&facts, &merge, &unnamed).is_empty());
        // A different compile error after the merge is not a repeat.
        let first = check_failures(&failed_check(&[], "exit 101"), "error[E0425]: a\n");
        let second = check_failures(&failed_check(&[], "exit 101"), "error[E0308]: b\n");
        let facts = Facts {
            check_merged_failure: Some((merge.clone(), first.clone())),
            ..Facts::default()
        };
        assert!(repeated(&facts, &merge, &second).is_empty());
        assert_eq!(repeated(&facts, &merge, &first), first);
        assert_eq!(
            check_failures(&failed_check(&[], "timeout"), ""),
            ["timeout"]
        );
    }

    /// t-1496's failure: a repo scan, named on repo-checks.sh's last line,
    /// is a failure by that name, so it repeats on the merge of main.
    #[test]
    fn a_failed_repo_scan_is_named_and_repeats() {
        let log = "yard/tests/restarts.rs:322: hermetic finding\n\
                   repo-checks.sh: hermetic: FAILED (exit 1), 0.42 s\n\
                   repo-checks.sh: failed: scan:hermetic\n\
                   local-check: repo-checks failed 3s\n";
        let failures = check_failures(&failed_check(&[], "exit 1"), log);
        assert_eq!(failures, ["scan:hermetic"]);
        let merge = CommitSha("m1".to_string());
        let facts = Facts {
            check_merged_failure: Some((merge.clone(), failures.clone())),
            ..Facts::default()
        };
        assert_eq!(repeated(&facts, &merge, &failures), failures);
    }

    /// A failure repeats only on the merge recorded for it, and only in
    /// what it shares with the failure merged onto.
    #[test]
    fn a_repeat_is_a_shared_failure_on_the_merge_made_for_it() {
        let merge = CommitSha("m1".to_string());
        let facts = Facts {
            check_merged_failure: Some((merge.clone(), vec!["a::one".to_string()])),
            ..Facts::default()
        };
        let now = ["a::one".to_string(), "c::three".to_string()];
        assert_eq!(repeated(&facts, &merge, &now), ["a::one"]);
        assert!(repeated(&facts, &merge, &["c::three".to_string()]).is_empty());
        let other = CommitSha("h2".to_string());
        assert!(repeated(&facts, &other, &now).is_empty());
        assert!(repeated(&Facts::default(), &merge, &now).is_empty());
    }
}
