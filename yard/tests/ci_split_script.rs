//! A pull request's checks split over several jobs (t-2306): what `check`
//! needs of them in `.github/workflows/yard.yml`, and
//! `scripts/merge-parts.py`, which joins the parts' reports into one and fails
//! unless every listed test has exactly one result.

#[path = "../src/testing/hermetic.rs"]
mod hermetic;

use std::path::{Path, PathBuf};

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

fn workflow() -> yaml_rust2::Yaml {
    let path = Path::new(CRATE).join("../.github/workflows/yard.yml");
    let text = std::fs::read_to_string(path).unwrap();
    yaml_rust2::YamlLoader::load_from_str(&text)
        .unwrap()
        .remove(0)
}

/// A pull request's checks are split over several jobs and `check` is the one
/// GitHub requires (t-2306): it needs each of them, runs whatever they ended
/// as, since GitHub takes a skipped required check as passed, and fails unless
/// each succeeded. Each has a time limit, as a hung job gives no verdict.
#[test]
fn check_needs_every_job_of_the_split_and_each_has_a_time_limit() {
    let workflow = workflow();
    let jobs = &workflow["jobs"];
    let mut split: Vec<&str> = Vec::new();
    for (name, job) in jobs.as_hash().unwrap() {
        if job["if"].as_str() == Some("github.event_name == 'pull_request'") {
            split.push(name.as_str().unwrap());
        }
    }
    assert_eq!(split, ["build", "tests", "lint", "root"]);
    let check = &jobs["check"];
    let needs: Vec<&str> = check["needs"]
        .as_vec()
        .unwrap()
        .iter()
        .map(|job| job.as_str().unwrap())
        .collect();
    assert_eq!(needs, split);
    assert_eq!(check["if"].as_str(), Some("${{ always() }}"));
    // The Linux suite outgrew 25 minutes on one machine (t-1527), as it still
    // runs on main.
    assert_eq!(check["timeout-minutes"].as_i64(), Some(35));
    for name in split {
        let job = &jobs[name];
        assert!(
            job["timeout-minutes"].as_i64().is_some_and(|m| m <= 30),
            "{name}"
        );
        assert_eq!(job["runs-on"].as_str(), Some("ubuntu-latest"), "{name}");
        assert!(job["permissions"].is_badvalue(), "{name}");
        assert!(job["continue-on-error"].is_badvalue(), "{name}");
    }

    // The step that judges them, run on what GitHub would hand it.
    let judge = check["steps"]
        .as_vec()
        .unwrap()
        .iter()
        .find(|step| step["env"]["NEEDS"].as_str() == Some("${{ toJSON(needs) }}"))
        .expect("a step that reads `needs`");
    assert_eq!(
        judge["if"].as_str(),
        Some("${{ always() && github.event_name == 'pull_request' }}")
    );
    let passes = |needs: &str| {
        hermetic::command("bash")
            .args(["-ec", judge["run"].as_str().unwrap()])
            .env("NEEDS", needs)
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(passes(
        r#"{"build":{"result":"success"},"tests":{"result":"success"}}"#
    ));
    for result in ["failure", "skipped", "cancelled"] {
        let needs =
            format!(r#"{{"build":{{"result":"success"}},"tests":{{"result":"{result}"}}}}"#);
        assert!(!passes(&needs), "{result}");
    }
    assert!(!passes("{}"));
}

/// Each part of the split runs its share of the suite from the one archive,
/// with the quarantine filter, and `check` holds the entries against the full
/// list once (t-2306).
#[test]
fn the_parts_share_the_suite_and_the_quarantine_filter() {
    let workflow = workflow();
    let runs = |job: &str, part: &str| -> Vec<String> {
        workflow["jobs"][job]["steps"]
            .as_vec()
            .unwrap()
            .iter()
            .filter_map(|step| step["run"].as_str())
            .filter(|run| run.contains(part))
            .map(str::to_string)
            .collect()
    };
    let tests = &workflow["jobs"]["tests"];
    assert_eq!(tests["strategy"]["fail-fast"].as_bool(), Some(false));
    let parts: Vec<i64> = tests["strategy"]["matrix"]["part"]
        .as_vec()
        .unwrap()
        .iter()
        .map(|part| part.as_i64().unwrap())
        .collect();
    let all: Vec<i64> = (1..=parts.len() as i64).collect();
    assert_eq!(parts, all, "a share no part runs");
    let suite = runs("tests", "cargo nextest run");
    assert_eq!(suite.len(), 1);
    for part in [
        r#"-E "$(bash scripts/quarantine-skips.sh yard --nextest)""#,
        "--profile ci",
        "--archive-file",
        r#"--partition "hash:${{ matrix.part }}/${{ strategy.job-total }}""#,
    ] {
        assert!(suite[0].contains(part), "{part}: {}", suite[0]);
    }
    // The viewer's browser test fails, not skips, where a browser is missing.
    let step = tests["steps"]
        .as_vec()
        .unwrap()
        .iter()
        .find(|step| step["run"].as_str() == Some(&suite[0]));
    let required = &step.unwrap()["env"]["YARD_REQUIRE_BROWSERS"];
    assert_eq!(required.as_str(), Some("1"));
    assert_eq!(runs("tests", "CHROME_HEADLESS_SHELL=").len(), 1);
    assert_eq!(runs("build", "cargo nextest archive").len(), 1);
    assert_eq!(runs("check", "--check-listed").len(), 1);
    assert_eq!(runs("check", "scripts/merge-parts.py").len(), 1);
}

/// The list `build` uploads: two binaries, `yard` with a test the quarantine
/// filter leaves out.
const LIST: &str = r#"{"rust-suites": {
  "yard": {"binary-id": "yard", "testcases": {
    "a": {"filter-match": {"status": "matches"}},
    "b": {"filter-match": {"status": "matches"}},
    "quarantined": {"filter-match": {"status": "mismatch", "reason": "expression"}}}},
  "yard::cli": {"binary-id": "yard::cli", "testcases": {
    "c": {"filter-match": {"status": "matches"}}}}}}"#;

const PASSED_A: &str =
    r#"<testsuite name="yard" tests="1" failures="0"><testcase name="a" time="1.0"/></testsuite>"#;
const FAILED_B: &str = r#"<testsuite name="yard" tests="1" failures="1"><testcase name="b" time="2.0"><failure type="test failure">left &lt; right</failure></testcase></testsuite>"#;
const PASSED_C: &str =
    r#"<testsuite name="yard::cli" tests="1" failures="0"><testcase name="c"/></testsuite>"#;

/// The artifacts as the download step leaves them, a folder each: the list,
/// and a report for each part, whose suites are given.
fn downloaded(name: &str, parts: &[&str]) -> PathBuf {
    let root = hermetic::temp_path(name);
    let _ = std::fs::remove_dir_all(&root);
    let list = root.join("parts/yard-part-list");
    std::fs::create_dir_all(&list).unwrap();
    std::fs::write(list.join("binaries.json"), LIST).unwrap();
    for (at, suites) in parts.iter().enumerate() {
        let part = root.join(format!("parts/yard-part-{}", at + 1));
        std::fs::create_dir_all(&part).unwrap();
        let text = format!("<testsuites name=\"nextest-run\">{suites}</testsuites>");
        std::fs::write(part.join("junit.xml"), text).unwrap();
    }
    root
}

/// The script's success and output, writing to `out` under `root`.
fn merge(root: &Path) -> (bool, String) {
    let output = hermetic::command("python3")
        .arg(Path::new(CRATE).join("scripts/merge-parts.py"))
        .arg(root.join("parts"))
        .arg(root.join("out"))
        .output()
        .unwrap();
    let said = String::from_utf8(output.stdout.clone()).unwrap();
    assert!(output.stderr.is_empty(), "{output:?}");
    (output.status.success(), said)
}

/// The list's entries the script added: each a binary with a test to run and,
/// having no result, a failure of yardd's verdict.
fn added(root: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(root.join("out/binaries.json")).unwrap();
    let list: serde_json::Value = serde_json::from_str(&text).unwrap();
    list["rust-suites"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(key, _)| key.starts_with("merge-parts: "))
        .map(|(key, suite)| {
            let cases = suite["testcases"].as_object().unwrap();
            assert!(
                cases
                    .values()
                    .all(|c| c["filter-match"]["status"] == "matches")
            );
            key["merge-parts: ".len()..].to_string()
        })
        .collect()
}

/// A failed test is its own part's to be red for: the merge only carries it.
#[test]
fn the_parts_reports_become_one_with_every_result_once() {
    let root = downloaded(
        "merge-parts-whole",
        &[PASSED_A, &[FAILED_B, PASSED_C].concat()],
    );
    let (ok, said) = merge(&root);
    assert!(ok, "{said}");
    assert_eq!(
        said,
        "merge-parts: 3 results from 2 parts, 3 tests listed\n"
    );
    let report = std::fs::read_to_string(root.join("out/junit.xml")).unwrap();
    assert_eq!(report.matches("<testsuite name=\"yard\"").count(), 1);
    assert_eq!(report.matches("<testcase ").count(), 3);
    assert_eq!(report.matches("<failure ").count(), 1);
    assert!(report.contains("left &lt; right"), "{report}");
    assert!(added(&root).is_empty());
}

#[test]
fn a_part_with_no_report_fails_and_names_what_did_not_run() {
    let root = downloaded("merge-parts-missing", &[PASSED_A, PASSED_C]);
    let (ok, said) = merge(&root);
    assert!(!ok);
    let problem = "1 test(s) of yard in no part's report, b first";
    assert!(said.contains(problem), "{said}");
    assert_eq!(added(&root), [problem]);
}

#[test]
fn a_test_two_parts_ran_or_the_list_lacks_fails() {
    let extra = r#"<testsuite name="yard"><testcase name="quarantined"/></testsuite>"#;
    let whole = [PASSED_A, FAILED_B, PASSED_C].concat();
    let root = downloaded("merge-parts-twice", &[&whole, PASSED_A, extra]);
    let (ok, _) = merge(&root);
    assert!(!ok);
    assert_eq!(
        added(&root),
        [
            "yard a has 2 results",
            "yard quarantined ran and is not in the test list"
        ]
    );
}

#[test]
fn a_report_cut_short_fails() {
    let whole = [PASSED_A, FAILED_B, PASSED_C].concat();
    let root = downloaded("merge-parts-cut", &[&whole, ""]);
    std::fs::write(root.join("parts/yard-part-2/junit.xml"), "<testsuites><tes").unwrap();
    let (ok, _) = merge(&root);
    assert!(!ok);
    let added = added(&root);
    assert_eq!(added.len(), 1, "{added:?}");
    assert!(added[0].starts_with("yard-part-2/junit.xml cannot be read"));
}

/// The build failed: no artifact is written, which fails yardd's verdict.
#[test]
fn no_list_writes_no_report() {
    let root = downloaded("merge-parts-no-list", &[]);
    std::fs::remove_dir_all(root.join("parts/yard-part-list")).unwrap();
    let (ok, said) = merge(&root);
    assert!(!ok);
    assert!(said.contains("0 test lists"), "{said}");
    assert!(!root.join("out").exists());
}
