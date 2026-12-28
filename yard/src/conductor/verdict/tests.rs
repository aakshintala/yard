//! The verdict's rules, one test each, against artifacts of the shape
//! D-858-1 names: `junit.xml` from nextest's `ci` profile and
//! `binaries.json` from `cargo nextest list`, in its full shape and the
//! older binaries-only one.

use std::path::Path;

use super::*;

const WORKFLOW: &str = "yard";
const JOB: &str = "test (linux)";
const ARTIFACT: &str = "yard-junit-linux";

fn test_jobs() -> Vec<TestJob> {
    vec![TestJob {
        job: JOB.to_string(),
        artifact: ARTIFACT.to_string(),
        parts: vec![],
    }]
}

fn binaries(ids: &[&str]) -> String {
    let entries: Vec<String> = ids
        .iter()
        .map(|id| {
            format!(
                r#""{id}": {{"binary-id": "{id}", "binary-name": "x", "kind": "lib", "build-platform": "target"}}"#
            )
        })
        .collect();
    format!(
        r#"{{"rust-build-meta": {{}}, "rust-binaries": {{{}}}}}"#,
        entries.join(", ")
    )
}

/// A nextest JUnit report: each suite a binary-id with its cases, each
/// case (name, outcome).
fn junit(suites: &[(&str, &[(&str, Outcome)])]) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites name=\"nextest-run\" tests=\"1\">\n",
    );
    for (binary, cases) in suites {
        xml.push_str(&format!(
            "  <testsuite name=\"{binary}\" tests=\"{}\">\n",
            cases.len()
        ));
        for (name, outcome) in *cases {
            match outcome {
                Outcome::Passed => xml.push_str(&format!(
                    "    <testcase name=\"{name}\" classname=\"{binary}\" time=\"0.1\">\n    </testcase>\n"
                )),
                Outcome::Failed => xml.push_str(&format!(
                    "    <testcase name=\"{name}\" classname=\"{binary}\"><failure type=\"test failure\">thread &apos;x&apos; panicked &lt;here&gt;</failure><system-err><![CDATA[<testcase name=\"fake\">]]></system-err></testcase>\n"
                )),
                Outcome::Flaky => xml.push_str(&format!(
                    "    <testcase name=\"{name}\" classname=\"{binary}\"><flakyFailure type=\"test failure\"/></testcase>\n"
                )),
                Outcome::Skipped => xml.push_str(&format!(
                    "    <testcase name=\"{name}\" classname=\"{binary}\"><skipped/></testcase>\n"
                )),
            }
        }
        xml.push_str("  </testsuite>\n");
    }
    xml.push_str("</testsuites>\n");
    xml
}

fn run(conclusion: &str, job: &str, files: Option<(String, String)>) -> RunRead {
    let mut artifacts = BTreeMap::new();
    if let Some((junit, binaries)) = files {
        artifacts.insert(
            ARTIFACT.to_string(),
            BTreeMap::from([
                (JUNIT_FILE.to_string(), junit),
                (BINARIES_FILE.to_string(), binaries),
            ]),
        );
    }
    RunRead {
        workflow: WORKFLOW.to_string(),
        status: "completed".to_string(),
        conclusion: Some(conclusion.to_string()),
        jobs: vec![
            RunJob {
                name: "clippy".to_string(),
                conclusion: Some("success".to_string()),
                seconds: 0,
            },
            RunJob {
                name: JOB.to_string(),
                conclusion: Some(job.to_string()),
                seconds: 0,
            },
        ],
        artifacts,
        logs: BTreeMap::new(),
    }
}

fn id(binary: &str, test: &str) -> TestId {
    TestId {
        workflow: WORKFLOW.to_string(),
        job: JOB.to_string(),
        binary: binary.to_string(),
        test: test.to_string(),
    }
}

fn verdict(runs: &[RunRead], main: &[TestId], targets: &[&str]) -> Verdict {
    let failures = match read_failures(runs, &test_jobs()) {
        Ok(failures) => failures,
        Err(why) => return Verdict::Pending(why),
    };
    let targets: Vec<String> = targets.iter().map(|t| t.to_string()).collect();
    judge(
        &failures,
        &main.iter().cloned().collect(),
        &targets,
        CiVerdict::KnownFailing,
        FlakePolicy::PassOnRerun,
    )
}

/// A head whose `yard` binary fails `store::tests::slow`, every binary
/// reporting.
fn failing_head() -> RunRead {
    let report = junit(&[
        (
            "yard",
            &[
                ("store::tests::slow", Outcome::Failed),
                ("store::tests::fast", Outcome::Passed),
            ],
        ),
        ("yard::end_to_end", &[("merges", Outcome::Passed)]),
    ]);
    run(
        "failure",
        "failure",
        Some((report, binaries(&["yard", "yard::end_to_end"]))),
    )
}

#[test]
fn split_parts_are_judged_by_the_report_job() {
    let mut jobs = test_jobs();
    jobs[0].parts = vec!["tests (1)".into(), "tests (2)".into()];
    let mut head = failing_head();
    head.jobs.push(RunJob {
        name: "tests (1)".into(),
        conclusion: Some("failure".into()),
        seconds: 0,
    });
    let decide = |run: &RunRead, main: &[TestId]| {
        let failures = read_failures(std::slice::from_ref(run), &jobs).unwrap();
        judge(
            &failures,
            &main.iter().cloned().collect(),
            &[],
            CiVerdict::KnownFailing,
            FlakePolicy::PassOnRerun,
        )
    };
    let known = id("yard", "store::tests::slow");
    assert_eq!(
        decide(&head, std::slice::from_ref(&known)),
        Verdict::Success {
            forgiven: vec![known.clone()]
        }
    );
    assert!(matches!(decide(&head, &[]), Verdict::Failure { .. }));
    for report in [Some("success"), Some("skipped"), None] {
        let mut run = head.clone();
        if let Some(conclusion) = report {
            run.jobs[1].conclusion = Some(conclusion.into());
        } else {
            run.jobs.remove(1);
        }
        let failures = read_failures(&[run], &jobs).unwrap();
        assert!(
            failures
                .other
                .iter()
                .any(|s| s.contains("tests (1) ended failure")),
            "{:?}",
            failures.other
        );
    }
    let mut cancelled = head.clone();
    cancelled.jobs.last_mut().unwrap().conclusion = Some("cancelled".into());
    assert!(
        read_failures(&[cancelled], &jobs)
            .unwrap()
            .other
            .iter()
            .any(|s| s.contains("tests (1) ended cancelled"))
    );
    let mut missing = head.clone();
    missing
        .artifacts
        .get_mut(ARTIFACT)
        .unwrap()
        .insert(BINARIES_FILE.into(), binaries(&["yard", "missing"]));
    assert!(
        read_failures(&[missing], &jobs)
            .unwrap()
            .other
            .iter()
            .any(|s| s.contains("binary missing has no result"))
    );
    let without_parts = failing_head();
    assert_eq!(
        read_failures(std::slice::from_ref(&without_parts), &jobs),
        read_failures(&[without_parts], &test_jobs())
    );
}

#[test]
fn a_failed_build_in_a_test_is_classified_without_hiding_other_tests() {
    let xml = r#"<testsuites><testsuite name="yard">
        <testcase name="builds_program"><failure>yard did not build:
error: could not compile `yard`</failure></testcase>
        <testcase name="real_failure"><failure>assertion failed</failure></testcase>
        <testcase name="expected_output"><system-out>build failed</system-out></testcase>
        <testcase name="retried_build"><flakyFailure><![CDATA[error: could not compile `yard`]]></flakyFailure></testcase>
    </testsuite></testsuites>"#;
    let head = run(
        "failure",
        "failure",
        Some((xml.to_string(), binaries(&["yard"]))),
    );
    let failures = read_failures(std::slice::from_ref(&head), &test_jobs()).unwrap();
    assert_eq!(
        failures.build_failed,
        [id("yard", "builds_program"), id("yard", "retried_build")]
    );
    assert!(failures.tests.contains(&id("yard", "real_failure")));
    assert!(failures.other.is_empty());
    let main = main_failing(&[head], &test_jobs()).unwrap();
    assert!(main.contains(&id("yard", "builds_program")));
    let Verdict::Success { forgiven } = judge(
        &failures,
        &main,
        &[],
        CiVerdict::KnownFailing,
        FlakePolicy::PassOnRerun,
    ) else {
        panic!("both failures on main must be forgiven")
    };
    assert!(forgiven.contains(&id("yard", "builds_program")));
    let Verdict::Failure { new, .. } = judge(
        &failures,
        &std::collections::BTreeSet::new(),
        &[],
        CiVerdict::KnownFailing,
        FlakePolicy::PassOnRerun,
    ) else {
        panic!("the build failure must fail the verdict when absent on main")
    };
    assert_eq!(
        new.iter()
            .filter(|entry| entry.contains("builds_program"))
            .count(),
        1
    );
}

#[test]
fn a_failure_main_has_now_is_forgiven_and_named() {
    let main = [id("yard", "store::tests::slow")];
    let got = verdict(&[failing_head()], &main, &[]);
    assert_eq!(
        got,
        Verdict::Success {
            forgiven: vec![id("yard", "store::tests::slow")]
        }
    );
    assert_eq!(
        got.description(Some("0123456789abcdef")),
        "passed; 1 test known failing on main at 01234567"
    );
    assert_eq!(got.state(), "success");
}

#[test]
fn the_same_test_name_in_another_binary_is_not_forgiven() {
    let main = [id("yard::end_to_end", "store::tests::slow")];
    let got = verdict(&[failing_head()], &main, &[]);
    let Verdict::Failure { new, forgiven } = got else {
        panic!("expected a failure, got {got:?}");
    };
    assert!(forgiven.is_empty());
    assert_eq!(new, ["yard/test (linux): yard store::tests::slow"]);
}

#[test]
fn the_same_test_in_another_job_is_not_forgiven() {
    let mut on_mac = id("yard", "store::tests::slow");
    on_mac.job = "test (macos)".to_string();
    let got = verdict(&[failing_head()], &[on_mac], &[]);
    assert_eq!(got.state(), "failure");
}

#[test]
fn a_binary_on_the_list_with_no_report_fails_naming_it() {
    let report = junit(&[("yard", &[("store::tests::fast", Outcome::Passed)])]);
    let head = run(
        "failure",
        "failure",
        Some((report, binaries(&["yard", "yard::end_to_end"]))),
    );
    let got = verdict(&[head], &[], &[]);
    let Verdict::Failure { new, .. } = got else {
        panic!("expected a failure, got {got:?}");
    };
    assert!(
        new.iter()
            .any(|n| n.contains("binary yard::end_to_end has no result")),
        "{new:?}"
    );
}

#[test]
fn a_failed_test_job_with_no_failed_test_fails() {
    let report = junit(&[("yard", &[("store::tests::fast", Outcome::Passed)])]);
    let head = run("failure", "failure", Some((report, binaries(&["yard"]))));
    let got = verdict(&[head], &[], &[]);
    assert_eq!(got.state(), "failure");
}

/// A test job that failed only its `--check-listed` step, every test
/// passed, names the stale entry its log gives, not a failure with no failed
/// test, and the entry is no test a failure group could share (t-1252).
#[test]
fn a_stale_quarantine_entry_in_the_log_is_named_and_not_a_test() {
    let report = junit(&[("yard", &[("store::tests::fast", Outcome::Passed)])]);
    let mut head = run("failure", "failure", Some((report, binaries(&["yard"]))));
    let entry = "ui::cards::tests::a_waiting_permission_card_allows_once_or_denies_with_a_note";
    let line = format!(
        "2026-12-01T10:00:00.0000000Z quarantine-skips: error: scripts/quarantine/app/{entry} \
         names no test in the app workspace; rename it to the test's new full name or delete it"
    );
    head.logs.insert(
        JOB.to_string(),
        format!("Run bash scripts/quarantine-skips.sh\n{line}\n{line}\nquarantine-skips: 1 app entry file(s) name no compiled test\n"),
    );
    let got = verdict(&[head], &[], &[]);
    let Verdict::Failure { new, forgiven } = got else {
        panic!("expected a failure, got {got:?}");
    };
    assert!(forgiven.is_empty());
    let want = format!("stale quarantine entry scripts/quarantine/app/{entry}");
    assert_eq!(new, std::slice::from_ref(&want));
    assert!(is_stale_quarantine(&new[0]));
    assert_eq!(identity(&new[0]), want, "the entry is its own identity");
    assert!(!is_stale_quarantine("yard/test (linux): yard a::b"));
    // A log with no such line still fails with no failed test.
    let report = junit(&[("yard", &[("store::tests::fast", Outcome::Passed)])]);
    let mut head = run("failure", "failure", Some((report, binaries(&["yard"]))));
    head.logs
        .insert(JOB.to_string(), "error: linker failed".to_string());
    let Verdict::Failure { new, .. } = verdict(&[head], &[], &[]) else {
        panic!("expected a failure");
    };
    assert_eq!(
        new,
        ["yard/test (linux) failed with no failed test in its report"]
    );
}

/// The line `--check-listed` prints when the tests did not build names no
/// entry, so the log yields no stale entry, and the job fails as any other
/// job with no failed test, the usual merge of main first (t-2094).
#[test]
fn a_tests_did_not_build_line_names_no_stale_entry() {
    let line = "quarantine-skips: error: no test list in target/nextest/ci/binaries.json: the tests did not build, so no entry can be checked";
    assert!(stale_quarantine_entries(line).is_empty());
    let report = junit(&[("yard", &[("store::tests::fast", Outcome::Passed)])]);
    let mut head = run("failure", "failure", Some((report, binaries(&["yard"]))));
    head.logs.insert(
        JOB.to_string(),
        format!("Run bash scripts/quarantine-skips.sh\n{line}\n"),
    );
    let Verdict::Failure { new, .. } = verdict(&[head], &[], &[]) else {
        panic!("expected a failure");
    };
    assert_eq!(
        new,
        ["yard/test (linux) failed with no failed test in its report"]
    );
}

/// A stale entry fails the verdict even when a failed test in the same job is
/// known on main and forgiven: the entry is read apart from the report.
#[test]
fn a_stale_quarantine_entry_fails_beside_a_failed_test_forgiven_by_main() {
    let mut head = failing_head();
    let entry = "ui::cards::tests::gone";
    head.logs.insert(
        JOB.to_string(),
        format!(
            "quarantine-skips: error: scripts/quarantine/app/{entry} names no test in the app workspace\n"
        ),
    );
    let main = [id("yard", "store::tests::slow")];
    let Verdict::Failure { new, forgiven } = verdict(&[head], &main, &[]) else {
        panic!("expected a failure");
    };
    assert_eq!(forgiven, [id("yard", "store::tests::slow")]);
    assert_eq!(
        new,
        [format!(
            "stale quarantine entry scripts/quarantine/app/{entry}"
        )]
    );
}

#[test]
fn a_test_job_with_no_artifact_fails_and_a_skipped_one_passes() {
    let got = verdict(&[run("failure", "failure", None)], &[], &[]);
    let Verdict::Failure { new, .. } = got else {
        panic!("expected a failure, got {got:?}");
    };
    assert_eq!(new, ["yard/test (linux) uploaded no yard-junit-linux"]);
    let got = verdict(&[run("success", "skipped", None)], &[], &[]);
    assert_eq!(got, Verdict::Success { forgiven: vec![] });
}

#[test]
fn a_non_test_job_that_failed_is_never_forgiven() {
    let mut head = failing_head();
    head.jobs[0].conclusion = Some("failure".to_string());
    let main = [id("yard", "store::tests::slow")];
    let got = verdict(&[head], &main, &[]);
    let Verdict::Failure { new, forgiven } = got else {
        panic!("expected a failure, got {got:?}");
    };
    assert_eq!(new, ["yard/clippy ended failure"]);
    assert_eq!(forgiven, [id("yard", "store::tests::slow")]);
}

#[test]
fn a_cancelled_or_running_run_gives_no_verdict() {
    let mut cancelled = failing_head();
    cancelled.conclusion = Some("cancelled".to_string());
    let got = verdict(&[run("success", "success", None), cancelled], &[], &[]);
    assert_eq!(got, Verdict::Pending("yard was cancelled".to_string()));
    assert_eq!(got.state(), "pending");
    let mut running = failing_head();
    running.status = "in_progress".to_string();
    running.conclusion = None;
    assert_eq!(verdict(&[running], &[], &[]).state(), "pending");
    assert_eq!(verdict(&[], &[], &[]).state(), "pending");
}

#[test]
fn a_fixes_main_target_test_is_never_forgiven() {
    let main = [id("yard", "store::tests::slow")];
    for target in ["store::tests::slow", "slow"] {
        let got = verdict(&[failing_head()], &main, &[target]);
        let Verdict::Failure { new, forgiven } = got else {
            panic!("expected a failure, got {got:?}");
        };
        assert!(forgiven.is_empty());
        assert!(new[0].ends_with("(fixes_main target)"), "{new:?}");
    }
}

#[test]
fn strict_forgives_nothing() {
    let failures = read_failures(&[failing_head()], &test_jobs()).unwrap();
    let main = BTreeSet::from([id("yard", "store::tests::slow")]);
    let got = judge(
        &failures,
        &main,
        &[],
        CiVerdict::Strict,
        FlakePolicy::PassOnRerun,
    );
    assert_eq!(got.state(), "failure");
}

#[test]
fn a_test_that_passed_on_retry_counts_as_the_flake_setting_says() {
    let report = junit(&[("yard", &[("store::tests::slow", Outcome::Flaky)])]);
    let head = run("success", "success", Some((report, binaries(&["yard"]))));
    let failures = read_failures(&[head], &test_jobs()).unwrap();
    assert_eq!(failures.flaky, [id("yard", "store::tests::slow")]);
    let judged = |flake| {
        judge(
            &failures,
            &BTreeSet::new(),
            &[],
            CiVerdict::KnownFailing,
            flake,
        )
    };
    assert_eq!(judged(FlakePolicy::PassOnRerun).state(), "success");
    assert_eq!(judged(FlakePolicy::Fail).state(), "failure");
}

#[test]
fn the_merge_time_recompute_catches_a_main_that_turned_green() {
    // Forgiven while main failed the test; at the merge main's list is
    // read again and no longer has it, so the same stored failures fail.
    let failures = read_failures(&[failing_head()], &test_jobs()).unwrap();
    let red = BTreeSet::from([id("yard", "store::tests::slow")]);
    let at_push = judge(
        &failures,
        &red,
        &[],
        CiVerdict::KnownFailing,
        FlakePolicy::PassOnRerun,
    );
    assert_eq!(at_push.state(), "success");
    let stored: Failures =
        serde_json::from_value(serde_json::to_value(&failures).unwrap()).unwrap();
    let at_merge = judge(
        &stored,
        &BTreeSet::new(),
        &[],
        CiVerdict::KnownFailing,
        FlakePolicy::PassOnRerun,
    );
    assert_eq!(
        at_merge,
        Verdict::Failure {
            new: vec!["yard/test (linux): yard store::tests::slow".to_string()],
            forgiven: vec![],
        }
    );
}

#[test]
fn main_failing_reads_main_s_failed_tests() {
    let main = main_failing(&[failing_head()], &test_jobs()).unwrap();
    assert_eq!(main, BTreeSet::from([id("yard", "store::tests::slow")]));
}

#[test]
fn junit_entities_cdata_and_self_closed_cases_are_read() {
    let xml = r#"<?xml version="1.0"?>
<!-- nextest -->
<testsuites>
  <testsuite name="yard::a&amp;b" tests="2">
    <testcase name="t::&quot;q&quot;"/>
    <testcase name="t::bad"><error message="x > y"/><system-out><![CDATA[</testcase>]]></system-out></testcase>
  </testsuite>
  <testsuite name="empty" tests="0"/>
</testsuites>"#;
    let report = parse_junit(xml).unwrap();
    assert_eq!(
        report.cases,
        [
            (
                "yard::a&b".to_string(),
                "t::\"q\"".to_string(),
                Outcome::Passed
            ),
            (
                "yard::a&b".to_string(),
                "t::bad".to_string(),
                Outcome::Failed
            ),
        ]
    );
    assert!(report.suites.contains("empty"));
}

#[test]
fn an_unreadable_report_fails_closed() {
    assert!(parse_junit("not xml").is_err());
    assert!(parse_junit("<testsuites><testsuite name=\"a\">").is_err());
    assert!(parse_binaries("{}").is_err());
    let head = run(
        "success",
        "success",
        Some(("garbage".to_string(), binaries(&["yard"]))),
    );
    assert_eq!(verdict(&[head], &[], &[]).state(), "failure");
}

#[test]
fn a_truncated_report_closing_no_root_is_refused() {
    assert!(parse_junit("<testsuites><testsuite name=\"yard\"/>").is_err());
    assert!(parse_junit("<testsuites><testsuite name=\"yard\"></testsuites>").is_err());
    assert!(parse_junit("<testsuites><testsuite name=\"a\"><testcase name=\"t\"/>").is_err());
    let head = run(
        "success",
        "success",
        Some((
            "<testsuites><testsuite name=\"yard\"/>".to_string(),
            binaries(&["yard"]),
        )),
    );
    assert_eq!(verdict(&[head], &[], &[]).state(), "failure");
}

#[test]
fn an_empty_suite_is_no_result_for_its_binary() {
    let report = junit(&[
        ("yard", &[("store::tests::slow", Outcome::Failed)]),
        ("yard::end_to_end", &[]),
    ]);
    let head = run(
        "failure",
        "failure",
        Some((report, binaries(&["yard", "yard::end_to_end"]))),
    );
    let main = [id("yard", "store::tests::slow")];
    let Verdict::Failure { new, .. } = verdict(&[head], &main, &[]) else {
        panic!("an empty suite must fail the verdict");
    };
    assert!(
        new.iter()
            .any(|n| n.contains("binary yard::end_to_end has no result")),
        "{new:?}"
    );
}

// What nextest 0.9 writes, captured by running it on a crate whose test
// binary aborts at start and on one cancelled by an earlier failure.
const ABORTED_AT_START: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<testsuites name="nextest-run" tests="2" failures="2" errors="0">
    <testsuite name="ntx::boot" tests="1" disabled="0" errors="0" failures="1">
        <testcase name="crashes" classname="ntx::boot" time="0.01">
            <failure message="process aborted with signal 6 (SIGABRT)" type="test abort"/>
        </testcase>
    </testsuite>
    <testsuite name="ntx" tests="1" disabled="0" errors="0" failures="1">
        <testcase name="store::tests::slow" classname="ntx" time="0.01">
            <failure message="panicked" type="test failure"/>
        </testcase>
    </testsuite>
</testsuites>
"#;

#[test]
fn a_binary_that_aborts_at_start_is_a_failed_case_and_never_forgiven() {
    let head = run(
        "failure",
        "failure",
        Some((
            ABORTED_AT_START.to_string(),
            binaries(&["ntx", "ntx::boot"]),
        )),
    );
    let main = [id("ntx", "store::tests::slow")];
    let Verdict::Failure { new, forgiven } = verdict(&[head], &main, &[]) else {
        panic!("expected a failure");
    };
    assert_eq!(forgiven, [id("ntx", "store::tests::slow")]);
    assert_eq!(new, ["yard/test (linux): ntx::boot crashes"]);
}

#[test]
fn a_listed_binary_cancelled_with_no_suite_fails_beside_a_forgiven_failure() {
    // After a failure nextest cancels the run: later binaries have no
    // testsuite element at all.
    let report = junit(&[("ntx", &[("store::tests::slow", Outcome::Failed)])]);
    let head = run(
        "failure",
        "failure",
        Some((report, binaries(&["ntx", "ntx::later"]))),
    );
    let main = [id("ntx", "store::tests::slow")];
    let Verdict::Failure { new, .. } = verdict(&[head], &main, &[]) else {
        panic!("expected a failure");
    };
    assert!(
        new.iter()
            .any(|n| n.contains("binary ntx::later has no result")),
        "{new:?}"
    );
}

/// `binaries.json` in nextest's full listing: each suite (binary-id, its
/// tests as (name, whether the filter matches it)).
fn full_list(suites: &[(&str, &[(&str, bool)])]) -> String {
    let entries: Vec<String> = suites
        .iter()
        .map(|(id, cases)| {
            let cases: Vec<String> = cases
                .iter()
                .map(|(name, matches)| {
                    let filter = match matches {
                        true => r#"{"status": "matches"}"#,
                        false => r#"{"status": "mismatch", "reason": "expression"}"#,
                    };
                    format!(r#""{name}": {{"kind": "test", "ignored": false, "filter-match": {filter}}}"#)
                })
                .collect();
            format!(
                r#""{id}": {{"binary-id": "{id}", "kind": "test", "status": "listed", "testcases": {{{}}}}}"#,
                cases.join(", ")
            )
        })
        .collect();
    format!(
        r#"{{"rust-build-meta": {{}}, "test-count": 1, "rust-suites": {{{}}}}}"#,
        entries.join(", ")
    )
}

#[test]
fn the_full_listing_expects_only_binaries_with_a_test_the_filter_matches() {
    let list = full_list(&[
        ("yard", &[("a", true), ("quarantined", false)]),
        ("yard::bin/yard", &[]),
        ("yard::filtered", &[("only", false)]),
    ]);
    assert_eq!(parse_binaries(&list).unwrap(), ["yard"]);
}

#[test]
fn a_missing_or_unknown_filter_status_makes_the_listing_unreadable() {
    let missing =
        r#"{"rust-suites": {"a": {"binary-id": "a", "testcases": {"t": {"kind": "test"}}}}}"#;
    assert!(parse_binaries(missing).is_err());
    let odd = missing.replace(r#""kind": "test""#, r#""filter-match": {"status": "wat"}"#);
    assert!(parse_binaries(&odd).is_err());
}

#[test]
fn a_test_less_binary_on_the_full_listing_does_not_fail_a_forgiven_head() {
    // The job failed only in a test main fails too: the binary with no
    // tests, which has no testsuite, is not "has no result" (t-950).
    let report = junit(&[("yard", &[("store::tests::slow", Outcome::Failed)])]);
    let list = full_list(&[
        ("yard", &[("store::tests::slow", true)]),
        ("yard::bin/yard", &[]),
    ]);
    let head = run("failure", "failure", Some((report, list)));
    let main = [id("yard", "store::tests::slow")];
    assert_eq!(
        verdict(&[head], &main, &[]),
        Verdict::Success {
            forgiven: vec![id("yard", "store::tests::slow")]
        }
    );
}

#[test]
fn a_passed_job_vouches_for_binaries_it_did_not_report() {
    // PR #1916: every check passed, but the binaries-only list named
    // `yard::bin/yard`, which has no tests and so no testsuite (t-950).
    let report = junit(&[("yard", &[("store::tests::fast", Outcome::Passed)])]);
    let head = run(
        "success",
        "success",
        Some((report, binaries(&["yard", "yard::bin/yard"]))),
    );
    assert_eq!(
        verdict(&[head], &[], &[]),
        Verdict::Success { forgiven: vec![] }
    );
}

#[test]
fn a_docs_only_run_uploads_an_empty_report_and_passes() {
    // A docs-only PR skips the Rust steps; the workflow uploads the empty
    // report below in their place, so the test job still has an artifact.
    // The report and listing are the exact text of that step.
    let empty_junit = r#"<?xml version="1.0" encoding="UTF-8"?><testsuites name="nextest-run" tests="0" failures="0" errors="0"></testsuites>"#;
    let empty_list = r#"{"rust-build-meta": {}, "test-count": 0, "rust-suites": {}}"#;
    let head = run(
        "success",
        "success",
        Some((empty_junit.to_string(), empty_list.to_string())),
    );
    assert_eq!(
        verdict(&[head], &[], &[]),
        Verdict::Success { forgiven: vec![] }
    );
}

/// A `new` entry is as `flake.seen` names the test: the full identity (a
/// job name with spaces too) and the `fixes_main` mark are both dropped, and
/// any other entry stands for itself (F-5392).
#[test]
fn identity_is_the_test_of_a_new_entry_whatever_its_spelling() {
    let main = [id("yard", "store::tests::slow")];
    let got = verdict(&[failing_head()], &main, &["store::tests::slow"]);
    let Verdict::Failure { new, .. } = got else {
        panic!("expected a failure, got {got:?}");
    };
    assert_eq!(identity(&new[0]), "store::tests::slow");
    let plain = id("yard", "store::tests::slow").to_string();
    assert!(plain.starts_with("yard/test (linux): "), "{plain}");
    assert_eq!(identity(&plain), "store::tests::slow");
    for same in [
        "store::tests::slow",
        "job:yard/test",
        "yard/clippy ended failure",
    ] {
        assert_eq!(identity(same), same);
    }
}

/// A split run's joined report (t-2306): a part that never reported fails the
/// head even where the only test that did fail is forgiven.
#[test]
fn a_part_missing_from_a_joined_report_is_not_forgiven() {
    let root = crate::testing::temp_path("verdict-merge-parts");
    let _ = std::fs::remove_dir_all(&root);
    let parts = root.join("parts");
    let (listed, part) = (parts.join("yard-part-list"), parts.join("yard-part-1"));
    std::fs::create_dir_all(&listed).unwrap();
    std::fs::create_dir_all(&part).unwrap();
    let list = full_list(&[("yard", &[("a", true), ("b", true)])]);
    std::fs::write(listed.join(BINARIES_FILE), list).unwrap();
    std::fs::write(part.join("outcome"), "failure 1\n").unwrap();
    let judged = |cases: &[(&str, Outcome)]| {
        std::fs::write(part.join(JUNIT_FILE), junit(&[("yard", cases)])).unwrap();
        crate::testing::command("python3")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/merge-parts.py"))
            .args([&parts, &root])
            .args(["1", "1"])
            .output()
            .unwrap();
        let read = |name: &str| std::fs::read_to_string(root.join(name)).unwrap();
        let files = (read(JUNIT_FILE), read(BINARIES_FILE));
        verdict(
            &[run("failure", "failure", Some(files))],
            &[id("yard", "a")],
            &[],
        )
    };
    let whole = judged(&[("a", Outcome::Failed), ("b", Outcome::Passed)]);
    assert!(matches!(whole, Verdict::Success { .. }), "{whole:?}");
    let short = judged(&[("a", Outcome::Failed)]);
    let Verdict::Failure { new, .. } = short else {
        panic!("{short:?}");
    };
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(
        new[0].contains("1 test(s) of yard in no part's report"),
        "{new:?}"
    );
}
