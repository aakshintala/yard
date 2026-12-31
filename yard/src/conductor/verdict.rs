//! The CI verdict yardd posts as `yard/ci` (ci-throughput.md section 1).
//! Pure: the conductor reads the runs, jobs and reports on a head and on
//! main's decided head, and this decides. It fails closed: an input it
//! cannot read fails the verdict or leaves it pending, never passes it.
//!
//! Holds: The `yard/ci` verdict (pure; `docs/design/ci-throughput.md`,
//! section 1): `TestId`, `RunRead`, `Failures`, `Verdict`; `read_failures`,
//! `judge`, `main_failing`, the readers of nextest's `junit.xml` and
//! `binaries.json`, and of a stale quarantine entry's line in a job's log.
//!
//! Edit it for: The verdict's rules and what an artifact holds.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::config::{CiVerdict, FlakePolicy, TestJob};
use crate::ports::github::RunJob;
use crate::ports::job_runner::test_report::build_failed_output;

/// The commit status context the verdict is posted under.
pub(crate) const CI_CONTEXT: &str = "yard/ci";

/// The two files in a test job's artifact (D-858-1).
pub(crate) const JUNIT_FILE: &str = "junit.xml";
pub(crate) const BINARIES_FILE: &str = "binaries.json";

/// A test's full identity: workflow, job, nextest binary-id and test name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub(crate) struct TestId {
    pub(crate) workflow: String,
    pub(crate) job: String,
    pub(crate) binary: String,
    pub(crate) test: String,
}

impl std::fmt::Display for TestId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}/{}: {} {}",
            self.workflow, self.job, self.binary, self.test
        )
    }
}

/// How one test case ended in a JUnit report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    Passed,
    /// Failed, then passed on a nextest retry.
    Flaky,
    Failed,
    Skipped,
}

/// One test job's artifact, read: the binaries it built and each case's
/// outcome, by binary.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Report {
    pub(crate) binaries: Vec<String>,
    /// Each case as (binary, test, outcome).
    pub(crate) cases: Vec<(String, String, Outcome)>,
    /// The testsuites the JUnit has, by binary-id, a suite with no case
    /// included.
    pub(crate) suites: BTreeSet<String>,
    /// Failed cases whose captured output reports a failed build.
    pub(crate) build_failed: BTreeSet<(String, String)>,
    /// Failure message and captured output, by binary and test.
    pub(crate) output: BTreeMap<(String, String), String>,
}

/// One Actions run on a head, with its jobs and what each test job's
/// artifact held: `None` when the run has no artifact of the job's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunRead {
    pub(crate) workflow: String,
    pub(crate) status: String,
    pub(crate) conclusion: Option<String>,
    pub(crate) jobs: Vec<RunJob>,
    /// By artifact name: its files, by file name. An artifact the run did
    /// not upload is absent.
    pub(crate) artifacts: BTreeMap<String, BTreeMap<String, String>>,
    /// By job name: the log of each failed test job, where it was read. A
    /// failed job with no failed test is read in it for a stale quarantine
    /// entry ([`stale_quarantine_entries`]).
    pub(crate) logs: BTreeMap<String, String>,
}

/// What a head's runs failed, before main's list is laid over it. Stored in
/// `verdict.posted` so the merge's recompute reads no report again.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Failures {
    /// Failed tests, by full identity.
    #[serde(default)]
    pub(crate) tests: Vec<TestId>,
    /// Tests that failed and passed a nextest retry.
    #[serde(default)]
    pub(crate) flaky: Vec<TestId>,
    /// Tests whose captured failure output identifies a failed build.
    #[serde(default)]
    pub(crate) build_failed: Vec<TestId>,
    /// Failures no main list forgives: a non-test job that failed, a test
    /// job with no report, an unrun binary, a failed job whose report names
    /// no failed test, a stale quarantine entry its log names.
    #[serde(default)]
    pub(crate) other: Vec<String>,
}

/// The verdict on a head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Verdict {
    /// No verdict yet: a run is not finished, or was cancelled.
    Pending(String),
    /// Every condition holds; `forgiven` are the failures main has now.
    Success { forgiven: Vec<TestId> },
    /// `new` names each failure that is not forgiven, first the one the
    /// status describes.
    Failure {
        new: Vec<String>,
        forgiven: Vec<TestId>,
    },
}

impl Verdict {
    /// The commit status state: `pending`, `success` or `failure`.
    pub(crate) fn state(&self) -> &'static str {
        match self {
            Verdict::Pending(_) => "pending",
            Verdict::Success { .. } => "success",
            Verdict::Failure { .. } => "failure",
        }
    }

    /// The status's description, at most 140 characters as GitHub allows.
    pub(crate) fn description(&self, main_commit: Option<&str>) -> String {
        let text = match self {
            Verdict::Pending(why) => format!("no verdict: {why}"),
            Verdict::Success { forgiven } if forgiven.is_empty() => "passed".to_string(),
            Verdict::Success { forgiven } => {
                let at = main_commit.map(|c| &c[..c.len().min(8)]).unwrap_or("?");
                let tests = if forgiven.len() == 1 { "test" } else { "tests" };
                format!(
                    "passed; {} {tests} known failing on main at {at}",
                    forgiven.len()
                )
            }
            Verdict::Failure { new, .. } => {
                let first = new.first().map(String::as_str).unwrap_or("failed");
                if new.len() > 1 {
                    format!("{first} (+{} more)", new.len() - 1)
                } else {
                    first.to_string()
                }
            }
        };
        if text.chars().count() <= 140 {
            return text;
        }
        let mut cut: String = text.chars().take(139).collect();
        cut.push('…');
        cut
    }
}

/// Condition 1 to 3: read every run on a head. `Err` is the pending
/// reason: no runs, or one not finished or cancelled.
pub(crate) fn read_failures(runs: &[RunRead], test_jobs: &[TestJob]) -> Result<Failures, String> {
    if runs.is_empty() {
        return Err("no Actions run on the head".to_string());
    }
    for run in runs {
        if run.status != "completed" {
            return Err(format!("{} is {}", run.workflow, run.status));
        }
        match run.conclusion.as_deref() {
            Some("cancelled") => return Err(format!("{} was cancelled", run.workflow)),
            None => return Err(format!("{} has no conclusion", run.workflow)),
            _ => {}
        }
    }
    let mut failures = Failures::default();
    for run in runs {
        for job in &run.jobs {
            let conclusion = job.conclusion.as_deref();
            let test_job = test_jobs.iter().find(|t| t.job == job.name);
            let Some(test_job) = test_job else {
                let covered_part = conclusion == Some("failure")
                    && test_jobs.iter().any(|test| {
                        test.parts.contains(&job.name)
                            && run.jobs.iter().any(|report| {
                                report.name == test.job
                                    && report.conclusion.as_deref() == Some("failure")
                            })
                    });
                if !covered_part && !matches!(conclusion, Some("success" | "skipped")) {
                    failures.other.push(format!(
                        "{}/{} ended {}",
                        run.workflow,
                        job.name,
                        conclusion.unwrap_or("unfinished")
                    ));
                }
                continue;
            };
            match conclusion {
                Some("skipped") => continue,
                Some("success" | "failure") => {}
                other => {
                    failures.other.push(format!(
                        "{}/{} ended {}",
                        run.workflow,
                        job.name,
                        other.unwrap_or("unfinished")
                    ));
                    continue;
                }
            }
            let named = format!("{}/{}", run.workflow, job.name);
            // A quarantine entry that names no compiled test fails the job's
            // `--check-listed` step even when tests failed too, and a failed
            // test known on main may be forgiven: the entry is a failure of
            // its own, read before the report (t-1252).
            let stale = match (conclusion, run.logs.get(&job.name)) {
                (Some("failure"), Some(log)) => stale_quarantine_entries(log),
                _ => Vec::new(),
            };
            for entry in &stale {
                if !failures.other.contains(entry) {
                    failures.other.push(entry.clone());
                }
            }
            let Some(files) = run.artifacts.get(&test_job.artifact) else {
                failures
                    .other
                    .push(format!("{named} uploaded no {}", test_job.artifact));
                continue;
            };
            let report = match read_report(files) {
                Ok(report) => report,
                Err(why) => {
                    failures.other.push(format!("{named}: {why}"));
                    continue;
                }
            };
            let id = |binary: &str, test: &str| TestId {
                workflow: run.workflow.clone(),
                job: job.name.clone(),
                binary: binary.to_string(),
                test: test.to_string(),
            };
            // A suite with no case ran nothing of its binary. A job that
            // passed vouches for every binary: with no fail-fast, nextest
            // exits 0 only when each test it was asked to run passed, so a
            // binary it did not report had none to run (ci-throughput.md,
            // section 1, Prerequisites).
            let vouched = conclusion == Some("success");
            for binary in &report.binaries {
                if !vouched && !report.cases.iter().any(|(on, _, _)| on == binary) {
                    failures
                        .other
                        .push(format!("{named}: binary {binary} has no result"));
                }
            }
            let mut failed_any = false;
            for (binary, test, outcome) in &report.cases {
                if report
                    .build_failed
                    .contains(&(binary.clone(), test.clone()))
                {
                    failures.build_failed.push(id(binary, test));
                }
                match outcome {
                    Outcome::Failed => {
                        failed_any = true;
                        failures.tests.push(id(binary, test));
                    }
                    Outcome::Flaky => failures.flaky.push(id(binary, test)),
                    Outcome::Passed | Outcome::Skipped => {}
                }
            }
            if conclusion == Some("failure") && !failed_any && stale.is_empty() {
                failures
                    .other
                    .push(format!("{named} failed with no failed test in its report"));
            }
        }
    }
    failures.tests.sort();
    failures.tests.dedup();
    failures.build_failed.sort();
    failures.build_failed.dedup();
    failures.flaky.sort();
    failures.flaky.dedup();
    Ok(failures)
}

pub(crate) use crate::values::failure_identity::{
    FIXES_MAIN_TARGET, STALE_QUARANTINE, identity, is_stale_quarantine, is_target, names_no_test,
};

/// The line `quarantine-skips.sh --check-listed` prints for an entry that
/// names no compiled test, up to the entry.
const STALE_LINE: &str = "quarantine-skips: error: scripts/quarantine/";

/// Each stale quarantine entry `log` names, as a failure: an entry of
/// `scripts/quarantine/<ws>/` whose test was renamed or deleted, which
/// `quarantine-skips.sh --check-listed` reports as `quarantine-skips: error:
/// scripts/quarantine/<ws>/<test> names no test ...` (t-983). No merge of
/// main or rerun fixes one: the branch renames or deletes the file. Each
/// once, in the log's order.
pub(crate) fn stale_quarantine_entries(log: &str) -> Vec<String> {
    let mut entries: Vec<String> = Vec::new();
    for line in log.lines() {
        let Some(at) = line.find(STALE_LINE) else {
            continue;
        };
        let path = &line[at + "quarantine-skips: error: ".len()..];
        let Some((path, _)) = path.split_once(" names no test") else {
            continue;
        };
        if path.len() <= "scripts/quarantine/".len() || path.contains(' ') {
            continue;
        }
        let entry = format!("{STALE_QUARANTINE}{path}");
        if !entries.contains(&entry) {
            entries.push(entry);
        }
    }
    entries
}

/// Conditions 4 and 5: lay main's failing tests over a head's failures.
/// `targets` are the test names a `fixes_main` ticket was filed for.
pub(crate) fn judge(
    failures: &Failures,
    main: &BTreeSet<TestId>,
    targets: &[String],
    mode: CiVerdict,
    flake: FlakePolicy,
) -> Verdict {
    let mut new = failures.other.clone();
    let mut forgiven = Vec::new();
    let mut failed: Vec<&TestId> = failures.tests.iter().collect();
    if flake == FlakePolicy::Fail {
        failed.extend(failures.flaky.iter());
    }
    for test in failed {
        if is_target(targets, &test.test) {
            new.push(format!("{test}{FIXES_MAIN_TARGET}"));
        } else if mode == CiVerdict::KnownFailing && main.contains(test) {
            forgiven.push(test.clone());
        } else {
            new.push(test.to_string());
        }
    }
    if new.is_empty() {
        Verdict::Success { forgiven }
    } else {
        Verdict::Failure { new, forgiven }
    }
}

/// Main's failing tests from its decided head's runs: every failed test of
/// every test job. `Err` when a run cannot be read, so main's list is
/// unknown and nothing is forgiven.
pub(crate) fn main_failing(
    runs: &[RunRead],
    test_jobs: &[TestJob],
) -> Result<BTreeSet<TestId>, String> {
    let failures = read_failures(runs, test_jobs)?;
    Ok(failures.tests.into_iter().collect())
}

/// Read a test job's artifact: `junit.xml` and `binaries.json`. Either
/// missing or unreadable is an error naming it.
pub(crate) fn read_report(files: &BTreeMap<String, String>) -> Result<Report, String> {
    let junit = files
        .get(JUNIT_FILE)
        .ok_or_else(|| format!("no {JUNIT_FILE} in the artifact"))?;
    let binaries = files
        .get(BINARIES_FILE)
        .ok_or_else(|| format!("no {BINARIES_FILE} in the artifact"))?;
    let mut report = parse_junit(junit)?;
    report.binaries = parse_binaries(binaries)?;
    Ok(report)
}

/// The binary-ids a test job was asked to run, from `binaries.json`. The
/// full listing (`cargo nextest list --message-format json`, `rust-suites`)
/// gives each binary with at least one test the run's filter matches, so a
/// binary with no tests, or none left by the filter, is not on it. The
/// older binaries-only listing (`rust-binaries`) gives every binary built.
pub(crate) fn parse_binaries(text: &str) -> Result<Vec<String>, String> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("{BINARIES_FILE} is not JSON: {e}"))?;
    let mut ids = Vec::new();
    if let Some(suites) = value.get("rust-suites").and_then(|s| s.as_object()) {
        for (key, suite) in suites {
            let Some(cases) = suite.get("testcases").and_then(|c| c.as_object()) else {
                return Err(format!("{BINARIES_FILE}: suite {key} has no testcases"));
            };
            let mut runs = false;
            for (name, case) in cases {
                match case
                    .pointer("/filter-match/status")
                    .and_then(|s| s.as_str())
                {
                    Some("matches") => runs = true,
                    Some("mismatch") => {}
                    other => {
                        return Err(format!(
                            "{BINARIES_FILE}: test {name} in {key} has filter-match status {other:?}"
                        ));
                    }
                }
            }
            if runs {
                ids.push(binary_id(key, suite));
            }
        }
    } else if let Some(binaries) = value.get("rust-binaries").and_then(|b| b.as_object()) {
        for (key, binary) in binaries {
            ids.push(binary_id(key, binary));
        }
    } else {
        return Err(format!(
            "{BINARIES_FILE} has no rust-suites or rust-binaries"
        ));
    }
    ids.sort();
    Ok(ids)
}

fn binary_id(key: &str, entry: &serde_json::Value) -> String {
    entry
        .get("binary-id")
        .and_then(|id| id.as_str())
        .unwrap_or(key)
        .to_string()
}

/// Nextest's JUnit: one `<testsuite name="<binary-id>">` per binary, one
/// `<testcase name="<test>">` per test. A case with `<failure>` or
/// `<error>` failed; one with only `<flakyFailure>` passed on retry; one
/// with `<skipped>` did not run by choice.
pub(crate) fn parse_junit(text: &str) -> Result<Report, String> {
    let mut report = Report::default();
    let mut suite: Option<String> = None;
    let mut case: Option<(String, Outcome)> = None;
    let mut case_start: Option<usize> = None;
    let mut rest = text;
    let mut seen_root = false;
    // Every open element, so a cut or crossed document is refused.
    let mut open_elements: Vec<String> = Vec::new();
    while let Some(open) = rest.find('<') {
        rest = &rest[open..];
        if let Some(after) = rest.strip_prefix("<!--") {
            let end = after.find("-->").ok_or("junit.xml: unclosed comment")?;
            rest = &after[end + 3..];
            continue;
        }
        if let Some(after) = rest.strip_prefix("<![CDATA[") {
            let end = after.find("]]>").ok_or("junit.xml: unclosed CDATA")?;
            rest = &after[end + 3..];
            continue;
        }
        let end = tag_end(rest).ok_or("junit.xml: unclosed tag")?;
        let tag = &rest[1..end];
        rest = &rest[end + 1..];
        if tag.starts_with('?') || tag.starts_with('!') {
            continue;
        }
        if let Some(name) = tag.strip_prefix('/') {
            let name = name.trim();
            if open_elements.pop().as_deref() != Some(name) {
                return Err(format!("junit.xml: </{name}> closes nothing open"));
            }
            match name {
                "testsuite" => suite = None,
                "testcase" => {
                    let (test, outcome) = case.take().ok_or("junit.xml: stray </testcase>")?;
                    let binary = suite
                        .clone()
                        .ok_or("junit.xml: testcase outside testsuite")?;
                    if matches!(outcome, Outcome::Failed | Outcome::Flaky)
                        && let Some(start) = case_start.take()
                    {
                        let xml = &text[start..text.len() - rest.len()];
                        if build_failed_output(xml) {
                            report.build_failed.insert((binary.clone(), test.clone()));
                        }
                        report
                            .output
                            .insert((binary.clone(), test.clone()), case_output(xml));
                    }
                    report.cases.push((binary, test, outcome));
                }
                _ => {}
            }
            continue;
        }
        let closed = tag.ends_with('/');
        let tag = tag.trim_end_matches('/');
        let element = tag.split_whitespace().next().unwrap_or("");
        if !closed {
            open_elements.push(element.to_string());
        }
        match element {
            "testsuites" => seen_root = true,
            "testsuite" => {
                seen_root = true;
                let name = attribute(tag, "name").ok_or("junit.xml: testsuite with no name")?;
                report.suites.insert(name.clone());
                if !closed {
                    suite = Some(name);
                }
            }
            "testcase" => {
                let name = attribute(tag, "name").ok_or("junit.xml: testcase with no name")?;
                let binary = suite
                    .clone()
                    .ok_or("junit.xml: testcase outside testsuite")?;
                if closed {
                    report.cases.push((binary, name, Outcome::Passed));
                } else {
                    case_start = Some(text.len() - rest.len() - end - 1);
                    case = Some((name, Outcome::Passed));
                }
            }
            "failure" | "error" => {
                if let Some((_, outcome)) = case.as_mut() {
                    *outcome = Outcome::Failed;
                }
            }
            "flakyFailure" | "flakyError" => {
                if let Some((_, outcome)) = case.as_mut()
                    && *outcome == Outcome::Passed
                {
                    *outcome = Outcome::Flaky;
                }
            }
            "skipped" => {
                if let Some((_, outcome)) = case.as_mut()
                    && *outcome == Outcome::Passed
                {
                    *outcome = Outcome::Skipped;
                }
            }
            _ => {}
        }
    }
    if !seen_root {
        return Err("junit.xml has no testsuites".to_string());
    }
    if !open_elements.is_empty() || case.is_some() || suite.is_some() {
        return Err("junit.xml ends inside an open element".to_string());
    }
    Ok(report)
}

/// Extract the failure's message and the case's captured streams. The caller
/// has already validated the XML, including nesting and CDATA delimiters.
fn case_output(mut rest: &str) -> String {
    let mut output = String::new();
    let mut capture_depth = 0usize;
    while let Some(open) = rest.find('<') {
        if capture_depth > 0 {
            output.push_str(&decode(&rest[..open]));
        }
        rest = &rest[open..];
        if let Some(after) = rest.strip_prefix("<![CDATA[") {
            let Some(end) = after.find("]]>") else { break };
            if capture_depth > 0 {
                output.push_str(&after[..end]);
            }
            rest = &after[end + 3..];
            continue;
        }
        if let Some(after) = rest.strip_prefix("<!--") {
            let Some(end) = after.find("-->") else { break };
            rest = &after[end + 3..];
            continue;
        }
        let Some(end) = tag_end(rest) else { break };
        let tag = &rest[1..end];
        rest = &rest[end + 1..];
        let name = tag
            .trim_start_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_end_matches('/');
        if matches!(
            name,
            "failure" | "error" | "flakyFailure" | "flakyError" | "system-out" | "system-err"
        ) {
            if tag.starts_with('/') {
                capture_depth = capture_depth.saturating_sub(1);
                output.push('\n');
            } else {
                if let Some(message) = attribute(tag, "message") {
                    output.push_str(&message);
                    output.push('\n');
                }
                if !tag.ends_with('/') {
                    capture_depth += 1;
                }
            }
        }
    }
    output.trim().to_string()
}

/// The index of the `>` that closes the tag `text` starts with, quotes
/// skipped.
fn tag_end(text: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (at, c) in text.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '>') => return Some(at),
            _ => {}
        }
    }
    None
}

/// The value of `name="..."` in a tag, entities decoded.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let mut rest = tag;
    while let Some(at) = rest.find(name) {
        let before = rest[..at].chars().last();
        let after = rest[at + name.len()..].trim_start();
        rest = &rest[at + name.len()..];
        if !before.is_some_and(char::is_whitespace) {
            continue;
        }
        let Some(after) = after.strip_prefix('=') else {
            continue;
        };
        let after = after.trim_start();
        let quote = after.chars().next()?;
        if quote != '"' && quote != '\'' {
            return None;
        }
        let value = &after[1..];
        let end = value.find(quote)?;
        return Some(decode(&value[..end]));
    }
    None
}

fn decode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest.find(';') else {
            break;
        };
        let entity = &rest[1..end];
        let decoded = match entity {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix("#x")
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
#[path = "verdict/tests.rs"]
mod tests;
