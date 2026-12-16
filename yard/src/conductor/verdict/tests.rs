//! The verdict's rules, one test each, against artifacts of the shape
//! D-858-1 names: `junit.xml` from nextest's `ci` profile and
//! `binaries.json` from `cargo nextest list --list-type binaries-only`.

use super::*;

const WORKFLOW: &str = "yard";
const JOB: &str = "test (linux)";
const ARTIFACT: &str = "yard-junit-linux";

fn test_jobs() -> Vec<TestJob> {
    vec![TestJob {
        job: JOB.to_string(),
        artifact: ARTIFACT.to_string(),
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
