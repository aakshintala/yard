//! Push and pull request checks split over several jobs: what the joins need
//! and `scripts/merge-parts.py`, which validates the parts' reports.

use crate::hermetic;
use std::path::{Path, PathBuf};

const CRATE: &str = env!("CARGO_MANIFEST_DIR");

fn workflow() -> yaml_rust2::Yaml {
    let path = Path::new(CRATE).join("../.github/workflows/yard.yml");
    let text = std::fs::read_to_string(path).unwrap();
    yaml_rust2::YamlLoader::load_from_str(&text)
        .unwrap()
        .remove(0)
}

/// The app's join cannot pass when a split job failed, was skipped or cancelled.
#[test]
fn app_split_needs_every_job_and_each_must_succeed() {
    let text =
        std::fs::read_to_string(Path::new(CRATE).join("../.github/workflows/app.yml")).unwrap();
    let workflow = yaml_rust2::YamlLoader::load_from_str(&text)
        .unwrap()
        .remove(0);
    let jobs = &workflow["jobs"];
    let join = &jobs["app"];
    let needs: Vec<_> = join["needs"]
        .as_vec()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(needs, ["app-build", "app-tests", "app-lint", "app-web"]);
    assert_eq!(join["if"].as_str(), Some("${{ always() }}"));
    assert_eq!(
        jobs["app-tests"]["strategy"]["fail-fast"].as_bool(),
        Some(false)
    );
    let judge = join["steps"]
        .as_vec()
        .unwrap()
        .iter()
        .find(|s| s["env"]["NEEDS"].as_str() == Some("${{ toJSON(needs) }}"))
        .unwrap();
    assert_eq!(judge["if"].as_str(), Some("${{ always() }}"));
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
        r#"{"app-build":{"result":"success"},"app-tests":{"result":"success"},"app-lint":{"result":"success"},"app-web":{"result":"success"}}"#
    ));
    for name in ["app-build", "app-tests", "app-lint", "app-web"] {
        for result in ["failure", "skipped", "cancelled"] {
            let mut needs = serde_json::json!({"app-build":{"result":"success"},"app-tests":{"result":"success"},"app-lint":{"result":"success"},"app-web":{"result":"success"}});
            needs[name]["result"] = result.into();
            assert!(!passes(&needs.to_string()), "{name} {result}");
        }
    }
}

/// The app parts partition the non-live set and run its complement separately.
#[test]
fn app_parts_cover_the_suite_and_save_distinct_caches() {
    let text =
        std::fs::read_to_string(Path::new(CRATE).join("../.github/workflows/app.yml")).unwrap();
    let workflow = yaml_rust2::YamlLoader::load_from_str(&text)
        .unwrap()
        .remove(0);
    let jobs = &workflow["jobs"];
    let tests = &jobs["app-tests"];
    let parts: Vec<_> = tests["strategy"]["matrix"]["part"]
        .as_vec()
        .unwrap()
        .iter()
        .map(|v| v.as_i64().unwrap())
        .collect();
    assert_eq!(parts, [1, 2, 3, 4]);
    let run = tests["steps"]
        .as_vec()
        .unwrap()
        .iter()
        .filter_map(|s| s["run"].as_str())
        .find(|s| s.contains("cargo nextest run"))
        .unwrap();
    for expected in [
        "tomllib.load",
        "o.get(\"test-group\") == \"live-build\"",
        "($quarantine) & ($live)",
        "($quarantine) & !($live)",
        "hash:${{ matrix.part }}/3",
        "--archive-file",
        "--extract-to . --extract-overwrite",
    ] {
        assert!(run.contains(expected), "missing {expected}");
    }
    let mut keys = Vec::new();
    for job in ["app-build", "app-lint"] {
        let steps = jobs[job]["steps"].as_vec().unwrap();
        let cache = steps
            .iter()
            .find(|s| {
                s["uses"]
                    .as_str()
                    .unwrap_or_default()
                    .starts_with("Swatinem/rust-cache@")
            })
            .unwrap();
        assert_eq!(
            cache["with"]["save-if"].as_str(),
            Some("${{ github.event_name == 'push' }}")
        );
        keys.push(cache["with"]["key"].as_str().unwrap());
    }
    assert_eq!(keys, ["web-quick", "app-lint"]);
    let join = jobs["app"]["steps"].as_vec().unwrap();
    assert!(
        join.iter()
            .filter_map(|s| s["run"].as_str())
            .any(|s| s.contains("merge-parts.py") && s.contains("app-part"))
    );
    assert!(
        join.iter()
            .filter_map(|s| s["run"].as_str())
            .any(|s| s.contains("--check-listed"))
    );
}

/// The app prefix joins app reports without accidentally reading yard's parts.
#[test]
fn app_prefix_selects_app_artifacts() {
    let root = downloaded(
        "merge-app-prefix",
        &[PASSED_A, &[FAILED_B, PASSED_C].concat()],
    );
    for n in 1..=2 {
        std::fs::rename(
            root.join(format!("parts/yard-part-{n}")),
            root.join(format!("parts/app-part-{n}")),
        )
        .unwrap();
    }
    let output = hermetic::command("python3")
        .arg(Path::new(CRATE).join("scripts/merge-parts.py"))
        .arg(root.join("parts"))
        .arg(root.join("out"))
        .args(["2", "2", "app-part"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output);
    assert!(root.join("out/junit.xml").exists());
    std::fs::remove_dir_all(root.join("parts/app-part-2")).unwrap();
    let output = hermetic::command("python3")
        .arg(Path::new(CRATE).join("scripts/merge-parts.py"))
        .arg(root.join("parts"))
        .arg(root.join("out"))
        .args(["2", "2", "app-part"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("app-tests (2) uploaded no")
    );
    std::fs::remove_dir_all(root.join("parts/yard-part-list")).unwrap();
    let output = hermetic::command("python3")
        .arg(Path::new(CRATE).join("scripts/merge-parts.py"))
        .arg(root.join("parts"))
        .arg(root.join("out"))
        .args(["2", "2", "app-part"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("`app-build` failed")
    );
}

/// Both joins run even when a dependency fails, and refuse every non-success.
#[test]
fn check_needs_every_job_of_the_split_and_each_has_a_time_limit() {
    let workflow = workflow();
    let jobs = &workflow["jobs"];
    let split = ["build", "tests", "lint", "root"];
    for name in split {
        let job = &jobs[name];
        assert!(job["if"].is_badvalue(), "{name} must run on both events");
        assert!(job["timeout-minutes"].as_i64().is_some_and(|m| m <= 30));
        assert_eq!(job["runs-on"].as_str(), Some("ubuntu-latest"));
        assert!(job["permissions"].is_badvalue());
        assert!(job["continue-on-error"].is_badvalue());
    }
    for (name, expected) in [
        ("check", &split[..]),
        ("check-linux-arm64", &["arm-build", "arm-tests"][..]),
    ] {
        let check = &jobs[name];
        let needs: Vec<&str> = check["needs"]
            .as_vec()
            .unwrap()
            .iter()
            .map(|job| job.as_str().unwrap())
            .collect();
        assert_eq!(needs, expected);
        assert!(check["if"].as_str().unwrap().contains("always()"));
        let judge = check["steps"]
            .as_vec()
            .unwrap()
            .iter()
            .find(|step| step["env"]["NEEDS"].as_str() == Some("${{ toJSON(needs) }}"))
            .expect("a step that reads needs");
        assert_eq!(judge["if"].as_str(), Some("${{ always() }}"));
        let passes = |needs: &str| {
            hermetic::command("bash")
                .args(["-ec", judge["run"].as_str().unwrap()])
                .env("NEEDS", needs)
                .output()
                .unwrap()
                .status
                .success()
        };
        let all: serde_json::Map<String, serde_json::Value> = expected
            .iter()
            .map(|key| (key.to_string(), serde_json::json!({"result":"success"})))
            .collect();
        assert!(passes(&serde_json::to_string(&all).unwrap()));
        for key in expected {
            for result in ["failure", "skipped", "cancelled"] {
                let mut bad = all.clone();
                bad.insert(key.to_string(), serde_json::json!({"result":result}));
                assert!(
                    !passes(&serde_json::to_string(&bad).unwrap()),
                    "{name} {key} {result}"
                );
            }
        }
        assert!(!passes("{}"));
    }
    for name in ["arm-build", "arm-tests", "check-linux-arm64"] {
        let job = &jobs[name];
        let condition = job["if"].as_str().unwrap();
        assert!(condition.contains("github.event_name == 'push'"));
        assert!(condition.contains("github.ref == 'refs/heads/main'"));
        assert_eq!(job["runs-on"].as_str(), Some("ubuntu-22.04-arm"));
    }
}

#[test]
fn exactly_one_job_saves_each_cache_on_push() {
    let workflow = workflow();
    let mut saves = Vec::new();
    for (name, job) in workflow["jobs"].as_hash().unwrap() {
        for step in job["steps"].as_vec().into_iter().flatten() {
            if let Some(key) = step["with"]["shared-key"].as_str() {
                assert_eq!(
                    step["with"]["save-if"].as_str(),
                    Some("${{ github.event_name == 'push' }}")
                );
                saves.push((name.as_str().unwrap(), key));
            }
        }
    }
    assert_eq!(saves, [("build", "check"), ("lint", "lint")]);
}

#[test]
fn arm_parts_use_the_archive_and_the_same_report_validator() {
    let workflow = workflow();
    let jobs = &workflow["jobs"];
    let build = &jobs["arm-build"];
    let tests = &jobs["arm-tests"];
    let join = &jobs["check-linux-arm64"];
    assert_eq!(tests["needs"].as_str(), Some("arm-build"));
    assert_eq!(tests["strategy"]["fail-fast"].as_bool(), Some(false));
    let parts: Vec<i64> = tests["strategy"]["matrix"]["part"]
        .as_vec()
        .unwrap()
        .iter()
        .map(|part| part.as_i64().unwrap())
        .collect();
    assert_eq!(parts, [1, 2, 3, 4, 5, 6, 7, 8]);
    let runs = |job: &yaml_rust2::Yaml| -> String {
        job["steps"]
            .as_vec()
            .unwrap()
            .iter()
            .filter_map(|step| step["run"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let built = runs(build);
    assert!(built.contains("cargo nextest archive"));
    assert!(built.contains("cargo nextest list --profile ci"));
    let ran = runs(tests);
    assert!(ran.contains("--archive-file"));
    assert!(ran.contains("--partition"));
    assert!(ran.contains("quarantine-skips.sh yard --nextest"));
    assert!(!ran.contains("CHROME_HEADLESS_SHELL"));
    let joined = runs(join);
    let count = format!(r#" {} "$GITHUB_RUN_ATTEMPT""#, parts.len());
    assert!(
        joined
            .lines()
            .any(|line| line.contains("python3 scripts/merge-parts.py")
                && line.trim().ends_with(&count)),
        "{joined}"
    );
    assert!(joined.contains("arm-part-[0-9]*"));
    for job in [build, tests, join] {
        for step in job["steps"].as_vec().unwrap() {
            if let Some(name) = step["with"]["name"].as_str() {
                assert!(!name.starts_with("yard-part-") && name != "yard-tests");
            }
        }
    }
}

/// Root-only failures must reach the counted check without making an older
/// attempt's log look current.
#[test]
fn check_forwards_the_current_root_attempts_failed_test_names() {
    let workflow = workflow();
    let jobs = &workflow["jobs"];
    let root = jobs["root"]["steps"].as_vec().unwrap();
    let commands: String = root
        .iter()
        .filter_map(|step| step["run"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(commands.contains("tee \"$RUNNER_TEMP/yard-root-tests.log\""));
    assert!(commands.contains("log=\"$RUNNER_TEMP/yard-root-tests.log\""));
    let upload = root
        .iter()
        .find(|step| {
            step["with"]["name"].as_str() == Some("yard-root-log-${{ github.run_attempt }}")
        })
        .unwrap();
    assert!(
        upload["if"]
            .as_str()
            .unwrap()
            .contains("github.event_name == 'push'")
    );
    assert_eq!(
        upload["with"]["path"].as_str(),
        Some("${{ runner.temp }}/yard-root-tests.log")
    );
    let check = jobs["check"]["steps"].as_vec().unwrap();
    let download = check
        .iter()
        .find(|step| {
            step["with"]["pattern"].as_str() == Some("yard-root-log-${{ github.run_attempt }}")
        })
        .unwrap();
    assert!(
        download["if"]
            .as_str()
            .unwrap()
            .contains("needs.root.result == 'failure'")
    );
    let forward = check
        .iter()
        .find(|step| {
            step["run"]
                .as_str()
                .unwrap_or("")
                .contains("-name yard-root-tests.log")
        })
        .unwrap();
    assert_eq!(forward["if"].as_str(), download["if"].as_str());
    let temp = hermetic::temp_path("root-failure-log");
    let folder = temp.join("root-log/yard-root-log-2");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("yard-root-tests.log"),
        "test worker::ok ... ok\ntest worker::root_only ... FAILED\n",
    )
    .unwrap();
    let result = hermetic::command("bash")
        .args(["-ec", forward["run"].as_str().unwrap()])
        .env("RUNNER_TEMP", &temp)
        .output()
        .unwrap();
    assert!(result.status.success());
    assert_eq!(
        String::from_utf8(result.stdout).unwrap(),
        "test worker::root_only ... FAILED\n"
    );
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
    assert_eq!(parts, [1, 2, 3, 4, 5, 6, 7, 8], "a share no part runs");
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
    // The join expects every part of the matrix.
    let join = runs("check", "scripts/merge-parts.py");
    assert_eq!(join.len(), 1);
    let count = format!(r#" {} "$GITHUB_RUN_ATTEMPT""#, parts.len());
    assert!(join[0].trim().ends_with(&count), "{}", join[0]);
}

/// A part records how it ended after its last step that can fail it, and a
/// rerun replaces each artifact its earlier attempt uploaded (t-2306).
#[test]
fn a_part_records_how_it_ended_and_a_rerun_replaces_its_uploads() {
    let workflow = workflow();
    let steps = workflow["jobs"]["tests"]["steps"].as_vec().unwrap();
    let at = steps
        .iter()
        .position(|step| {
            let run = step["run"].as_str();
            run.is_some_and(|run| run.contains("${{ job.status }} $GITHUB_RUN_ATTEMPT"))
        })
        .expect("a step that records the outcome");
    assert_eq!(steps.len(), at + 3);
    let upload = &steps[at + 1]["with"];
    assert_eq!(
        upload["name"].as_str(),
        Some("yard-part-${{ matrix.part }}")
    );
    assert!(upload["path"].as_str().unwrap().contains("ci/outcome"));
    assert_eq!(steps[at + 2]["continue-on-error"].as_bool(), Some(true));

    let mut uploads = 0;
    for name in ["build", "tests", "check"] {
        for step in workflow["jobs"][name]["steps"].as_vec().unwrap() {
            let uses = step["uses"].as_str().unwrap_or_default();
            if uses.starts_with("actions/upload-artifact@") {
                assert_eq!(step["with"]["overwrite"].as_bool(), Some(true), "{step:?}");
                uploads += 1;
            }
        }
    }
    assert_eq!(uploads, 4);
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
/// and for each part of this attempt, the second, a report whose suites are
/// given and the outcome of a part that ended as its report says.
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
        let status = if suites.contains("<failure ") {
            "failure"
        } else {
            "success"
        };
        ended(&root, at + 1, &format!("{status} 2"));
    }
    root
}

fn ended(root: &Path, part: usize, outcome: &str) {
    let path = root.join(format!("parts/yard-part-{part}/outcome"));
    std::fs::write(path, format!("{outcome}\n")).unwrap();
}

/// The script's success and output, writing to `out` under `root`.
fn merge(root: &Path) -> (bool, String) {
    let count = std::fs::read_dir(root.join("parts"))
        .map(|dir| dir.count().saturating_sub(1))
        .unwrap();
    merge_parts(root, count)
}

/// As `merge`, expecting `count` parts.
fn merge_parts(root: &Path, count: usize) -> (bool, String) {
    let output = hermetic::command("python3")
        .arg(Path::new(CRATE).join("scripts/merge-parts.py"))
        .arg(root.join("parts"))
        .arg(root.join("out"))
        .args([&count.to_string(), "2"])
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
        &[PASSED_A, "", FAILED_B, "", "", PASSED_C, "", ""],
    );
    let (ok, said) = merge(&root);
    assert!(ok, "{said}");
    assert_eq!(
        said,
        "test b ... FAILED\nmerge-parts: 3 results from 8 parts, 3 tests listed\n"
    );
    let report = std::fs::read_to_string(root.join("out/junit.xml")).unwrap();
    assert_eq!(report.matches("<testsuite name=\"yard\"").count(), 1);
    assert_eq!(report.matches("<testcase ").count(), 3);
    assert_eq!(report.matches("<failure ").count(), 1);
    assert!(report.contains("left &lt; right"), "{report}");
    assert!(added(&root).is_empty());
}

/// Nothing is written, so yardd's verdict fails on the missing artifact.
fn refused(root: &Path, count: usize, why: &str) {
    let (ok, said) = merge_parts(root, count);
    assert!(!ok, "{said}");
    assert!(
        said.lines()
            .any(|line| line == format!("merge-parts: error: {why}")),
        "{said}"
    );
    assert!(!root.join("out").exists());
}

/// Even a part that had no test to run, so that no result is missing.
#[test]
fn a_part_with_no_report_fails_and_is_named() {
    let whole = [PASSED_A, FAILED_B, PASSED_C].concat();
    let root = downloaded("merge-parts-missing", &[&whole]);
    refused(&root, 2, "tests (2) uploaded no junit.xml");

    let root = downloaded("merge-parts-no-outcome", &[&whole, ""]);
    std::fs::remove_file(root.join("parts/yard-part-2/outcome")).unwrap();
    refused(&root, 2, "tests (2) uploaded no outcome");
}

/// Another part's failed test, which main may have too, explains nothing.
#[test]
fn a_failed_part_with_no_failed_test_of_its_own_fails_and_is_named() {
    let root = downloaded("merge-parts-unexplained", &[FAILED_B, PASSED_A, PASSED_C]);
    for status in ["failure", "cancelled"] {
        ended(&root, 2, &format!("{status} 2"));
        let why = format!("tests (2) ended {status} with no failed test that explains it");
        refused(&root, 3, &why);
    }
}

/// A rerun runs each failed part again: an earlier attempt's failed report
/// means this one uploaded none. A passed part keeps its report.
#[test]
fn an_earlier_attempts_report_counts_only_for_a_part_that_passed() {
    let root = downloaded("merge-parts-stale", &[FAILED_B, PASSED_A, PASSED_C]);
    ended(&root, 2, "success 1");
    let (ok, said) = merge(&root);
    assert!(ok, "{said}");

    std::fs::remove_dir_all(root.join("out")).unwrap();
    ended(&root, 1, "failure 1");
    let why = "tests (1) has only the report of attempt 1, which ended failure";
    refused(&root, 3, why);
}

#[test]
fn a_test_no_part_ran_fails_by_name() {
    let root = downloaded("merge-parts-unrun", &[PASSED_A, PASSED_C]);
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
    let (ok, said) = merge(&root);
    assert!(!ok);
    let why = "merge-parts: error: tests (2) left a report that cannot be read";
    assert!(said.contains(why), "{said}");
    assert!(said.contains("test b ... FAILED\n"), "{said}");
    assert!(!root.join("out").exists());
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

/// The two steps that run the lib tests under sudo, in `check` and again in
/// `root`, say `yard` is built already, so the test binary does not compile it
/// again as root (t-2522). A step is found by its `"$LIB_TEST"` run, and the
/// flag must be in the `sudo` command that runs it.
#[test]
fn every_step_that_runs_the_lib_tests_says_yard_is_built() {
    let workflow = workflow();
    let mut runs = 0;
    for (name, job) in workflow["jobs"].as_hash().unwrap() {
        for step in job["steps"].as_vec().into_iter().flatten() {
            let Some(run) = step["run"].as_str() else {
                continue;
            };
            let Some(at) = run.find("\"$LIB_TEST\"") else {
                continue;
            };
            runs += 1;
            let before = &run[..at];
            let command = &before[before.rfind("sudo").unwrap()..];
            assert!(
                command.contains("YARD_TEST_BINARY_BUILT=1"),
                "{name:?}: {command}"
            );
        }
    }
    // `as_root` and `two_users`, in `check` and in `root`.
    assert_eq!(runs, 4);
}
