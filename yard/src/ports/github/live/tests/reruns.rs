//! Reading failed CI, rerunning it, and the runs still pending.

use super::*;

/// Page `page` of the Actions runs on c1: (id, attempt, status, conclusion).
fn runs_on_c1(page: u32, runs: &[(i64, u32, &str, &str)]) -> Reply {
    let runs: Vec<String> = runs
        .iter()
        .map(|(id, attempt, status, conclusion)| {
            format!(
                r#"{{"id": {id}, "run_attempt": {attempt}, "status": "{status}",
                    "conclusion": {conclusion}}}"#
            )
        })
        .collect();
    reply(
        &format!("GET /repos/example/widgets/actions/runs?head_sha=c1&per_page=100&page={page}"),
        200,
        &format!(
            r#"{{"total_count": {}, "workflow_runs": [{}]}}"#,
            runs.len(),
            runs.join(",")
        ),
    )
}

/// Page `page` of the first attempt's jobs of `run`: (id, status, conclusion).
fn first_attempt_jobs(run: i64, page: u32, jobs: &[(i64, &str, &str)]) -> Reply {
    let jobs: Vec<String> = jobs
        .iter()
        .map(|(id, status, conclusion)| {
            format!(r#"{{"id": {id}, "status": "{status}", "conclusion": {conclusion}}}"#)
        })
        .collect();
    reply(
        &format!(
            "GET /repos/example/widgets/actions/runs/{run}/attempts/1/jobs?per_page=100&page={page}"
        ),
        200,
        &format!(
            r#"{{"total_count": {}, "jobs": [{}]}}"#,
            jobs.len(),
            jobs.join(",")
        ),
    )
}

fn rerun_post(run: i64, status: u16, body: &str) -> Reply {
    reply(
        &format!("POST /repos/example/widgets/actions/runs/{run}/rerun-failed-jobs"),
        status,
        body,
    )
}

fn rerun_c1(stub: &Stub, test: &str) -> Rerun {
    let h = harness(stub, test);
    h.code_host
        .rerun_failed(REPO, &CommitSha("c1".to_string()))
        .unwrap()
}

fn posts(stub: &Stub) -> Vec<String> {
    let lines = stub.lines().into_iter();
    lines
        .filter(|line| line.starts_with("POST /repos"))
        .collect()
}

const FAILURE: &str = r#""failure""#;
const SUCCESS: &str = r#""success""#;

#[test]
fn rerun_failed_reruns_each_failed_first_attempt_once_and_names_the_failed_tests() {
    let log = "2026-12-01T10:00:00Z test store::a ... ok\n\
               2026-12-01T10:00:01Z test store::b ... FAILED\n";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        // Run 1 failed on its first attempt; run 2 passed; run 3 was rerun
        // already, by an earlier call that crashed before it was recorded.
        runs_on_c1(
            1,
            &[
                (1, 1, "completed", FAILURE),
                (2, 1, "completed", SUCCESS),
                (3, 2, "in_progress", "null"),
            ],
        ),
        first_attempt_jobs(
            1,
            1,
            &[(11, "completed", SUCCESS), (12, "completed", FAILURE)],
        ),
        reply("GET /repos/example/widgets/actions/jobs/12/logs", 200, log),
        rerun_post(1, 201, "{}"),
        first_attempt_jobs(3, 1, &[(31, "completed", FAILURE)]),
        // An expired log names nothing and fails nothing.
        reply(
            "GET /repos/example/widgets/actions/jobs/31/logs",
            410,
            r#"{"message": "Gone"}"#,
        ),
    ]);
    assert_eq!(
        rerun_c1(&stub, "rerun"),
        Rerun::Requested {
            runs: vec![
                RunAttempt { run: 1, attempt: 2 },
                RunAttempt { run: 3, attempt: 2 }
            ],
            tests: vec!["store::b".to_string()],
        }
    );
    assert_eq!(
        posts(&stub),
        ["POST /repos/example/widgets/actions/runs/1/rerun-failed-jobs"]
    );
}

#[test]
fn a_failed_build_is_not_reported_as_a_rerun_flake() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        runs_on_c1(1, &[(1, 1, "completed", FAILURE)]),
        first_attempt_jobs(1, 1, &[(11, "completed", FAILURE)]),
        reply(
            "GET /repos/example/widgets/actions/jobs/11/logs",
            200,
            "error: could not compile widget\ntest widgets::build ... FAILED\n",
        ),
        rerun_post(1, 201, "{}"),
    ]);
    assert_eq!(
        rerun_c1(&stub, "build-failed"),
        Rerun::Requested {
            runs: vec![RunAttempt { run: 1, attempt: 2 }],
            tests: vec![],
        }
    );
}

#[test]
fn a_failed_job_whose_log_names_no_test_is_named_by_its_workflow_and_job() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            "GET /repos/example/widgets/actions/runs?head_sha=c1&per_page=100&page=1",
            200,
            r#"{"total_count": 1, "workflow_runs": [{"id": 1, "name": "CI",
                "run_attempt": 1, "status": "completed", "conclusion": "failure"}]}"#,
        ),
        reply(
            "GET /repos/example/widgets/actions/runs/1/attempts/1/jobs?per_page=100&page=1",
            200,
            r#"{"total_count": 2, "jobs": [
                {"id": 11, "name": "lint", "status": "completed", "conclusion": "failure"},
                {"id": 12, "name": "test", "status": "completed", "conclusion": "failure"}]}"#,
        ),
        reply(
            "GET /repos/example/widgets/actions/jobs/11/logs",
            200,
            "error: unused\n",
        ),
        reply(
            "GET /repos/example/widgets/actions/jobs/12/logs",
            200,
            "test store::b ... FAILED\n",
        ),
        rerun_post(1, 201, "{}"),
    ]);
    let Rerun::Requested { tests, .. } = rerun_c1(&stub, "rerun-job-name") else {
        panic!("expected a rerun");
    };
    assert_eq!(tests, ["job:CI/lint", "store::b"]);
}

fn one_failed_job_run(log: Reply) -> Vec<Reply> {
    vec![
        installation(),
        token(1),
        reply(
            "GET /repos/example/widgets/actions/runs?head_sha=c1&per_page=100&page=1",
            200,
            r#"{"total_count": 1, "workflow_runs": [{"id": 1, "name": "CI",
                "run_attempt": 1, "status": "completed", "conclusion": "failure"}]}"#,
        ),
        reply(
            "GET /repos/example/widgets/actions/runs/1/attempts/1/jobs?per_page=100&page=1",
            200,
            r#"{"total_count": 1, "jobs": [
                {"id": 12, "name": "console", "status": "completed", "conclusion": "failure"}]}"#,
        ),
        log,
        rerun_post(1, 201, "{}"),
    ]
}

/// CI reads a failed job's log with the repo's `failed_test_pattern`, the
/// patterns of a list one by one, past GitHub's timestamp on each line.
#[test]
fn ci_reads_failed_jobs_with_the_repos_failed_test_pattern() {
    let log = "2026-12-01T10:00:00.1234567Z test store::a ... FAILED\n\
               2026-12-01T10:00:01.1234567Z app.test.js: FAIL the role sheet shows a day\n\
               2026-12-01T10:00:02.1234567Z FAIL headless Chrome: timed out\n";
    let stub = Stub::start(one_failed_job_run(reply(
        "GET /repos/example/widgets/actions/jobs/12/logs",
        200,
        log,
    )));
    let h = harness(&stub, "rerun-pattern");
    let patterns = TestPatterns::Many(vec![
        r"^test (\S+) \.\.\. FAILED$".to_string(),
        r"^app\.test\.js: FAIL (.+)$".to_string(),
        r"^FAIL (headless Chrome):".to_string(),
    ]);
    let github = h.code_host.with_failed_test_patterns(HashMap::from([(
        REPO.to_string(),
        patterns.compile().unwrap(),
    )]));
    let Rerun::Requested { tests, .. } = github
        .rerun_failed(REPO, &CommitSha("c1".to_string()))
        .unwrap()
    else {
        panic!("expected a rerun");
    };
    assert_eq!(
        tests,
        ["store::a", "the role sheet shows a day", "headless Chrome"]
    );
}

/// An aggregate job that failed only because a part it needs did not
/// succeed is not named beside that part. One that failed for a reason of
/// its own is: a missing report of a part that succeeded, another step that
/// failed, or a missing test list with no failed merge behind it.
#[test]
fn an_aggregate_job_is_named_only_for_a_failure_of_its_own() {
    let step = |script: &str, output: &str| {
        format!(
            "2026-12-01T10:00:00.1Z ##[group]Run {script}\n\
             2026-12-01T10:00:01.1Z ##[endgroup]\n\
             2026-12-01T10:00:02.1Z {output}\n\
             2026-12-01T10:00:03.1Z ##[error]Process completed with exit code 1.\n"
        )
    };
    let merge = |part: u32| {
        step(
            "python3 scripts/merge-parts.py parts out 4 1",
            &format!("merge-parts: error: tests ({part}) uploaded no junit.xml"),
        )
    };
    let no_list = step(
        "bash scripts/quarantine-skips.sh yard --check-listed list",
        "quarantine-skips: error: no test list in list: the tests did not build",
    );
    let needs = step("jq -r results", "tests: cancelled");
    let lint = step("cargo clippy", "error: unused variable");
    for (case, log, own) in [
        (
            "dependency",
            [merge(3), no_list.clone(), needs.clone()].concat(),
            false,
        ),
        (
            "another part",
            [merge(2), no_list.clone(), needs.clone()].concat(),
            true,
        ),
        (
            "own step",
            [lint, merge(3), no_list.clone(), needs.clone()].concat(),
            true,
        ),
        ("list alone", [no_list, needs].concat(), true),
    ] {
        let stub = Stub::start(vec![
            installation(),
            token(1),
            reply(
                "GET /repos/example/widgets/actions/runs?head_sha=c1&per_page=100&page=1",
                200,
                r#"{"total_count": 1, "workflow_runs": [{"id": 1, "name": "CI",
                    "run_attempt": 1, "status": "completed", "conclusion": "failure"}]}"#,
            ),
            reply(
                "GET /repos/example/widgets/actions/runs/1/attempts/1/jobs?per_page=100&page=1",
                200,
                r#"{"total_count": 2, "jobs": [
                    {"id": 11, "name": "check", "status": "completed", "conclusion": "failure"},
                    {"id": 12, "name": "tests (3)", "status": "completed", "conclusion": "cancelled"}]}"#,
            ),
            reply("GET /repos/example/widgets/actions/jobs/11/logs", 200, &log),
            reply("GET /repos/example/widgets/actions/jobs/12/logs", 200, ""),
            rerun_post(1, 201, "{}"),
        ]);
        let Rerun::Requested { tests, .. } = rerun_c1(&stub, "rerun-aggregate") else {
            panic!("expected a rerun");
        };
        let mut expected = vec!["job:CI/tests (3)"];
        if own {
            expected.insert(0, "job:CI/check");
        }
        assert_eq!(tests, expected, "{case}");
    }
}

/// A failed job whose log cannot be had still counts: it is named by its
/// workflow and job, so a retry it passes records a flake.
#[test]
fn a_failed_job_with_no_log_is_named_by_its_workflow_and_job() {
    let stub = Stub::start(one_failed_job_run(reply(
        "GET /repos/example/widgets/actions/jobs/12/logs",
        404,
        r#"{"message": "Not Found"}"#,
    )));
    let Rerun::Requested { tests, .. } = rerun_c1(&stub, "rerun-no-log") else {
        panic!("expected a rerun");
    };
    assert_eq!(tests, ["job:CI/console"]);
}

#[test]
fn a_failed_run_with_a_job_still_running_is_not_rerun_yet() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        // Run 1 has a failed job and one still running, so it has no
        // conclusion; run 2 failed and completed, and waits for run 1.
        runs_on_c1(
            1,
            &[(1, 1, "in_progress", "null"), (2, 1, "completed", FAILURE)],
        ),
        first_attempt_jobs(
            1,
            1,
            &[(11, "completed", FAILURE), (12, "in_progress", "null")],
        ),
    ]);
    assert_eq!(rerun_c1(&stub, "rerun-not-yet"), Rerun::NotYet);
    assert!(posts(&stub).is_empty());
}

#[test]
fn a_run_that_timed_out_was_cancelled_or_failed_to_start_is_rerun() {
    for conclusion in ["timed_out", "cancelled", "startup_failure"] {
        let conclusion = format!(r#""{conclusion}""#);
        let stub = Stub::start(vec![
            installation(),
            token(1),
            runs_on_c1(1, &[(1, 1, "completed", &conclusion)]),
            first_attempt_jobs(1, 1, &[(11, "completed", &conclusion)]),
            reply("GET /repos/example/widgets/actions/jobs/11/logs", 200, ""),
            rerun_post(1, 201, "{}"),
        ]);
        let rerun = rerun_c1(&stub, "rerun-other-failures");
        let runs = vec![RunAttempt { run: 1, attempt: 2 }];
        let tests = Vec::new();
        assert_eq!(rerun, Rerun::Requested { runs, tests }, "{conclusion}");
    }
}

#[test]
fn a_rerun_github_refuses_or_no_run_to_rerun_is_refused() {
    for status in [403, 404, 422] {
        let stub = Stub::start(vec![
            installation(),
            token(1),
            runs_on_c1(1, &[(1, 1, "completed", FAILURE)]),
            first_attempt_jobs(1, 1, &[]),
            rerun_post(
                1,
                status,
                r#"{"message": "This workflow run cannot be rerun"}"#,
            ),
        ]);
        let Rerun::Refused(reason) = rerun_c1(&stub, "rerun-refused") else {
            panic!("expected a refusal for {status}");
        };
        assert_eq!(
            reason,
            format!("{status}: This workflow run cannot be rerun")
        );
    }
    let stub = Stub::start(vec![installation(), token(1), runs_on_c1(1, &[])]);
    assert_eq!(
        rerun_c1(&stub, "rerun-none"),
        Rerun::Refused("no failed GitHub Actions run on c1 to rerun".to_string())
    );
}

#[test]
fn rerun_failed_reads_every_page_of_runs_and_of_jobs() {
    // A full first page of passing runs, then the failed run on page two.
    let passing: Vec<(i64, u32, &str, &str)> =
        (100..200).map(|id| (id, 1, "completed", SUCCESS)).collect();
    // A full first page of passing jobs, then the failed job on page two.
    let jobs: Vec<(i64, &str, &str)> = (1000..1100).map(|id| (id, "completed", SUCCESS)).collect();
    let log = "test widgets::late ... FAILED\n";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        runs_on_c1(1, &passing),
        runs_on_c1(2, &[(1, 1, "completed", FAILURE)]),
        first_attempt_jobs(1, 1, &jobs),
        first_attempt_jobs(1, 2, &[(12, "completed", FAILURE)]),
        reply("GET /repos/example/widgets/actions/jobs/12/logs", 200, log),
        rerun_post(1, 201, "{}"),
    ]);
    let runs = vec![RunAttempt { run: 1, attempt: 2 }];
    let tests = vec!["widgets::late".to_string()];
    assert_eq!(
        rerun_c1(&stub, "rerun-pages"),
        Rerun::Requested { runs, tests }
    );
}

#[test]
fn past_reruns_reads_the_runs_past_their_first_attempt_and_asks_for_nothing() {
    let log = "test widgets::late ... FAILED\n";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        // Run 1 failed its first attempt and nobody reran it, run 2 passed,
        // run 3 was rerun, and run 4 is a first attempt still failing.
        runs_on_c1(
            1,
            &[
                (1, 1, "completed", FAILURE),
                (2, 1, "completed", SUCCESS),
                (3, 2, "completed", SUCCESS),
                (4, 1, "in_progress", "null"),
            ],
        ),
        first_attempt_jobs(3, 1, &[(31, "completed", FAILURE)]),
        reply("GET /repos/example/widgets/actions/jobs/31/logs", 200, log),
    ]);
    let h = harness(&stub, "past-reruns");
    let found = h
        .code_host
        .past_reruns(REPO, &CommitSha("c1".to_string()))
        .unwrap();
    assert_eq!(found.runs, [RunAttempt { run: 3, attempt: 2 }]);
    assert_eq!(found.tests, ["widgets::late"]);
    assert!(posts(&stub).is_empty());
}

/// An attempt the run has moved past says whether it was cancelled only
/// when asked for itself.
#[test]
fn job_failures_marks_the_jobs_of_a_cancelled_attempt() {
    let jobs = |attempt: u32, conclusion: &str| {
        reply(
            &format!(
                "GET /repos/example/widgets/actions/runs/1/attempts/{attempt}/jobs\
                 ?per_page=100&page=1"
            ),
            200,
            &format!(
                r#"{{"jobs": [{{"id": 11, "name": "CI", "status": "completed",
                    "conclusion": {conclusion}}}]}}"#
            ),
        )
    };
    let stub = Stub::start(vec![
        installation(),
        token(1),
        runs_on_c1(1, &[(1, 2, "completed", SUCCESS)]),
        jobs(1, FAILURE),
        reply(
            "GET /repos/example/widgets/actions/runs/1/attempts/1",
            200,
            r#"{"conclusion": "cancelled"}"#,
        ),
        reply("GET /repos/example/widgets/actions/jobs/11/logs", 404, "{}"),
        jobs(2, SUCCESS),
    ]);
    let h = harness(&stub, "job-failures");
    let found = h
        .code_host
        .job_failures(REPO, &CommitSha("c1".to_string()))
        .unwrap();
    // The run entry here has no workflow name.
    let failure = JobFailure {
        job: "/CI".to_string(),
        names: vec!["job:/CI".to_string()],
        cancelled: true,
    };
    assert_eq!(found, [failure]);
}

#[test]
fn a_failed_actions_check_carries_its_run_and_attempt() {
    let runs = r#"{"total_count": 3, "check_runs": [
        {"id": 51, "name": "test", "status": "completed", "conclusion": "failure",
         "app": {"slug": "github-actions"}},
        {"id": 52, "name": "lint", "status": "completed", "conclusion": "success",
         "app": {"slug": "github-actions"}},
        {"id": 53, "name": "other", "status": "completed", "conclusion": "failure",
         "app": {"slug": "other-ci"}}]}"#;
    let mut script = vec![installation(), token(1)];
    script.extend(read(
        pull(7, "open", "null", "c1"),
        runs.to_string(),
        statuses(&[("legacy", "failure")]),
    ));
    script.push(reply(
        "GET /repos/example/widgets/actions/jobs/51",
        200,
        r#"{"id": 51, "run_id": 9, "run_attempt": 2}"#,
    ));
    let stub = Stub::start(script);
    let h = harness(&stub, "fetch-run");
    let checks = h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap().checks;
    let attempt = Some(RunAttempt { run: 9, attempt: 2 });
    assert_eq!(
        checks,
        [
            Check {
                run: attempt,
                ..check("test", CheckState::Failed)
            },
            check("lint", CheckState::Passed),
            check("other", CheckState::Failed),
            Check {
                conclusion: None,
                ..check("legacy", CheckState::Failed)
            },
        ]
    );
}

/// parks.md P2: an alert names a check's run and the platform its job runs
/// on, which is the job's runner labels.
#[test]
fn a_failed_actions_check_names_the_platform_its_job_runs_on() {
    let runs = r#"{"total_count": 1, "check_runs": [
        {"id": 51, "name": "test", "status": "completed", "conclusion": "failure",
         "details_url": "https://github.com/example/widgets/actions/runs/9/job/51",
         "app": {"slug": "github-actions"}}]}"#;
    let mut script = vec![installation(), token(1)];
    script.extend(read(
        pull(7, "open", "null", "c1"),
        runs.to_string(),
        statuses(&[]),
    ));
    script.push(reply(
        "GET /repos/example/widgets/actions/jobs/51",
        200,
        r#"{"id": 51, "run_id": 9, "run_attempt": 2, "labels": ["ubuntu-latest"]}"#,
    ));
    let stub = Stub::start(script);
    let h = harness(&stub, "fetch-platform");
    let checks = h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap().checks;
    assert_eq!(checks[0].platform.as_deref(), Some("ubuntu-latest"));
    assert_eq!(checks[0].run.as_ref().unwrap().attempt, 2);
    assert_eq!(checks[0].named(), "test (run 9 on ubuntu-latest)");
}

/// parks.md P2: `pending_runs` reads the run and platform of each unfinished
/// Actions check, which `fetch_pr` leaves unread to save a call each.
#[test]
fn pending_runs_names_the_run_and_platform_of_each_unfinished_actions_check() {
    let runs = r#"{"total_count": 3, "check_runs": [
        {"id": 61, "name": "test (macos-14)", "status": "queued", "conclusion": null,
         "details_url": "https://github.com/example/widgets/actions/runs/8/job/61",
         "app": {"slug": "github-actions"}},
        {"id": 62, "name": "lint", "status": "completed", "conclusion": "success",
         "app": {"slug": "github-actions"}},
        {"id": 63, "name": "docs", "status": "in_progress", "conclusion": null,
         "app": {"slug": "other-ci"}}]}"#;
    let mut script = vec![installation(), token(1)];
    script.extend([
        reply(
            "GET /repos/example/widgets/commits/c1/check-runs?per_page=100&page=1",
            200,
            runs,
        ),
        reply(
            "GET /repos/example/widgets/commits/c1/status?per_page=100&page=1",
            200,
            &statuses(&[]),
        ),
        reply(
            "GET /repos/example/widgets/actions/jobs/61",
            200,
            r#"{"id": 61, "run_id": 8, "run_attempt": 1, "labels": ["self-hosted", "macOS"]}"#,
        ),
        reply(
            "GET /repos/example/widgets/actions/runs/8",
            200,
            r#"{"id": 8, "run_attempt": 1, "status": "in_progress", "conclusion": null}"#,
        ),
    ]);
    let stub = Stub::start(script);
    let h = harness(&stub, "pending-runs");
    let pending = h.code_host.pending_runs(REPO, "c1").unwrap();
    assert_eq!(pending[0].run.as_ref().unwrap().attempt, 1);
    let named: Vec<String> = pending.iter().map(Check::named).collect();
    assert_eq!(
        named,
        ["test (macos-14) (run 8 on self-hosted/macOS)", "docs"]
    );
}

/// An Actions check reported in_progress with no conclusion, whose run has
/// completed, is finished: it fails unless its run passed.
#[test]
fn an_in_progress_actions_check_of_a_finished_run_is_finished() {
    let runs = r#"{"total_count": 5, "check_runs": [
        {"id": 71, "name": "a", "status": "in_progress", "conclusion": null,
         "details_url": "https://github.com/example/widgets/actions/runs/9/job/71",
         "app": {"slug": "github-actions"}},
        {"id": 72, "name": "b", "status": "in_progress", "conclusion": null,
         "details_url": "https://github.com/example/widgets/actions/runs/no/job/72",
         "app": {"slug": "github-actions"}},
        {"id": 73, "name": "c", "status": "queued", "conclusion": null,
         "app": {"slug": "github-actions"}},
        {"id": 74, "name": "d", "status": "in_progress", "conclusion": null,
         "details_url": "https://github.com/example/widgets/actions/runs/11/job/74",
         "app": {"slug": "github-actions"}},
        {"id": 75, "name": "e", "status": "queued", "conclusion": null,
         "details_url": "https://github.com/example/widgets/actions/runs/12/job/75",
         "app": {"slug": "github-actions"}}]}"#;
    let mut script = vec![installation(), token(1)];
    script.extend(read(
        pull(7, "open", "null", "c1"),
        runs.to_string(),
        statuses(&[]),
    ));
    script.extend([
        reply(
            "GET /repos/example/widgets/actions/runs/9",
            200,
            r#"{"id": 9, "run_attempt": 1, "status": "completed", "conclusion": "failure"}"#,
        ),
        reply(
            "GET /repos/example/widgets/actions/jobs/71",
            200,
            r#"{"id": 71, "run_id": 9, "run_attempt": 2, "labels": ["ubuntu-latest"]}"#,
        ),
        reply(
            "GET /repos/example/widgets/actions/jobs/72",
            200,
            r#"{"id": 72, "run_id": 10, "run_attempt": 1}"#,
        ),
        reply(
            "GET /repos/example/widgets/actions/runs/10",
            200,
            r#"{"id": 10, "run_attempt": 1, "status": "in_progress", "conclusion": null}"#,
        ),
        reply(
            "GET /repos/example/widgets/actions/jobs/73",
            200,
            r#"{"id": 73, "run_id": 10, "run_attempt": 1}"#,
        ),
        reply(
            "GET /repos/example/widgets/actions/runs/11",
            200,
            r#"{"id": 11, "run_attempt": 1, "status": "completed", "conclusion": "success"}"#,
        ),
        reply(
            "GET /repos/example/widgets/actions/runs/12",
            200,
            r#"{"id": 12, "run_attempt": 1, "status": "in_progress", "conclusion": null}"#,
        ),
    ]);
    let stub = Stub::start(script);
    let h = harness(&stub, "fetch-finished-run");
    let checks = h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap().checks;
    let states: Vec<_> = checks.iter().map(|c| c.state).collect();
    assert_eq!(
        states,
        [
            CheckState::Failed,
            CheckState::Pending,
            CheckState::Pending,
            CheckState::Passed,
            CheckState::Pending
        ]
    );
    assert_eq!(checks[0].run, Some(RunAttempt { run: 9, attempt: 2 }));
    assert_eq!(checks[0].platform.as_deref(), Some("ubuntu-latest"));
}

/// A run or job with a conclusion but a status that is not completed, and a
/// job of a finished run whatever its status, count as finished when rerunning.
#[test]
fn rerun_failed_counts_a_conclusion_or_a_finished_run_as_finished() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        // The run reads in_progress with a failure conclusion.
        runs_on_c1(1, &[(1, 1, "in_progress", FAILURE)]),
        first_attempt_jobs(1, 1, &[(11, "in_progress", FAILURE)]),
        reply("GET /repos/example/widgets/actions/jobs/11/logs", 200, ""),
        rerun_post(1, 201, "{}"),
    ]);
    let rerun = rerun_c1(&stub, "rerun-in-progress-conclusion");
    assert!(matches!(rerun, Rerun::Requested { .. }));
    assert_eq!(posts(&stub).len(), 1);
}

#[test]
fn failed_logs_reads_finished_failed_job_of_unfinished_run() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        runs_on_c1(1, &[(1, 1, "in_progress", "null")]),
        first_attempt_jobs(1, 1, &[(11, "completed", FAILURE)]),
        reply(
            "GET /repos/example/widgets/actions/jobs/11/logs",
            200,
            "MISSED   src/a.rs:12:5: replace f with ()",
        ),
    ]);
    let h = harness(&stub, "failed-logs-unfinished-run");
    let logs = h
        .code_host
        .failed_logs(REPO, &CommitSha("c1".to_string()))
        .unwrap();
    assert_eq!(logs.len(), 1, "finished failed job's log must be available");
}

#[test]
fn ended_runs_leaves_out_a_run_going_unlisted_or_on_an_earlier_attempt() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        runs_on_c1(
            1,
            &[(1, 1, "in_progress", "null"), (2, 1, "completed", FAILURE)],
        ),
    ]);
    let h = harness(&stub, "ended-runs");
    let run = |run, attempt| RunAttempt { run, attempt };
    let asked = [run(1, 1), run(2, 1), run(2, 2), run(3, 1)];
    let ended = h
        .code_host
        .ended_runs(REPO, &CommitSha("c1".to_string()), &asked)
        .unwrap();
    assert_eq!(ended, [run(2, 1)]);
}

#[test]
fn an_unfinished_run_s_log_is_marked_so_and_left_out_of_the_ended_logs() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        runs_on_c1(1, &[(1, 1, "in_progress", "null")]),
        first_attempt_jobs(
            1,
            1,
            &[(11, "completed", FAILURE), (12, "in_progress", "null")],
        ),
        reply("GET /repos/example/widgets/actions/jobs/11/logs", 404, "{}"),
        runs_on_c1(1, &[(1, 1, "in_progress", "null")]),
    ]);
    let h = harness(&stub, "failed-logs-unfinished-marked");
    let commit = CommitSha("c1".to_string());
    let logs = h.code_host.failed_logs(REPO, &commit).unwrap();
    assert_eq!(logs.len(), 1, "a job still running has no log yet");
    assert!(logs[0].run_unfinished);
    assert_eq!(logs[0].log, "");
    let ended = h.code_host.ended_failed_logs(REPO, &commit).unwrap();
    assert!(ended.is_empty());
}

#[test]
fn failed_logs_reads_a_job_of_a_finished_run_whatever_its_status() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        runs_on_c1(1, &[(1, 1, "completed", FAILURE)]),
        first_attempt_jobs(
            1,
            1,
            &[(11, "in_progress", "null"), (12, "in_progress", FAILURE)],
        ),
        reply("GET /repos/example/widgets/actions/jobs/11/logs", 200, "a"),
        reply("GET /repos/example/widgets/actions/jobs/12/logs", 200, "b"),
    ]);
    let h = harness(&stub, "failed-logs-finished-run");
    let logs = h
        .code_host
        .failed_logs(REPO, &CommitSha("c1".to_string()))
        .unwrap();
    assert_eq!(logs.len(), 2);
}

/// A job reading in_progress with no conclusion, in a run that has failed,
/// has finished with it: its log is read for the tests a rerun names.
#[test]
fn rerun_failed_names_the_tests_of_an_in_progress_job_of_a_finished_run() {
    let log = "2026-12-01T10:00:01Z test store::c ... FAILED\n";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        runs_on_c1(1, &[(1, 1, "completed", FAILURE)]),
        first_attempt_jobs(1, 1, &[(11, "in_progress", "null")]),
        reply("GET /repos/example/widgets/actions/jobs/11/logs", 200, log),
        rerun_post(1, 201, "{}"),
    ]);
    let Rerun::Requested { tests, .. } = rerun_c1(&stub, "rerun-finished-run-job") else {
        panic!("expected a rerun");
    };
    assert_eq!(tests, ["store::c"]);
}

/// A head with more than a page of runs: the run on page 2 is read too, as
/// a verdict decided without it could pass over a failed run.
#[test]
fn commit_runs_reads_every_page() {
    let first: Vec<(i64, u32, &str, &str)> =
        (1..=100).map(|id| (id, 1, "completed", SUCCESS)).collect();
    let stub = Stub::start(vec![
        installation(),
        token(1),
        runs_on_c1(1, &first),
        runs_on_c1(2, &[(101, 1, "completed", FAILURE)]),
    ]);
    let h = harness(&stub, "commit-runs-pages");
    let runs = h.code_host.commit_runs(REPO, "c1").unwrap();
    assert_eq!(runs.len(), 101);
    let last = runs.last().unwrap();
    assert_eq!(
        last.run,
        RunAttempt {
            run: 101,
            attempt: 1
        }
    );
    assert_eq!(last.conclusion.as_deref(), Some("failure"));
}

fn run_read(status: u16, body: &str) -> Reply {
    reply("GET /repos/example/widgets/actions/runs/7", status, body)
}

fn cancel_run_7(stub: &Stub, test: &str) -> Result<RunAttempt, PortError> {
    let h = harness(stub, test);
    h.code_host
        .cancel_run(REPO, RunAttempt { run: 7, attempt: 1 })
}

#[test]
fn a_cancel_4xx_is_a_definite_refusal_but_a_5xx_is_not() {
    for status in [422, 500] {
        let stub = Stub::start(vec![
            installation(),
            token(1),
            reply(
                "POST /repos/example/widgets/actions/runs/7/cancel",
                status,
                "{}",
            ),
        ]);
        let error = cancel_run_7(&stub, "cancel-refusal").unwrap_err();
        assert_eq!(
            crate::ports::github::is_cancel_refused(&error),
            status == 422,
            "{error:?}"
        );
    }
}

#[test]
fn a_cancel_answers_the_attempt_the_run_reports_after_it() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            "POST /repos/example/widgets/actions/runs/7/cancel",
            202,
            "{}",
        ),
        run_read(200, r#"{"id": 7, "workflow_id": 1, "run_attempt": 2}"#),
    ]);
    let cancelled = cancel_run_7(&stub, "cancel-attempt").unwrap();
    assert_eq!(cancelled, RunAttempt { run: 7, attempt: 2 });
}

#[test]
fn a_cancel_whose_attempt_cannot_be_read_back_is_unconfirmed() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            "POST /repos/example/widgets/actions/runs/7/cancel",
            202,
            "{}",
        ),
        run_read(500, "{}"),
        run_read(500, "{}"),
        run_read(200, r#"{"id": 7, "workflow_id": 1}"#),
    ]);
    let error = cancel_run_7(&stub, "cancel-unread").unwrap_err();
    assert!(
        matches!(&error, PortError::Failed { message, .. } if message.contains("cancel unconfirmed")),
        "{error:?}"
    );
}

/// A pending Actions job whose run finished cancelled fails, and its
/// conclusion says `cancelled`, not the job's own null (t-913).
#[test]
fn a_pending_job_of_a_run_that_finished_cancelled_carries_that_conclusion() {
    let runs = r#"{"total_count": 1, "check_runs": [
        {"id": 71, "name": "a", "status": "in_progress", "conclusion": null,
         "app": {"slug": "github-actions"}}]}"#;
    let mut script = vec![installation(), token(1)];
    script.extend(read(
        pull(7, "open", "null", "c1"),
        runs.to_string(),
        statuses(&[]),
    ));
    script.extend([
        reply(
            "GET /repos/example/widgets/actions/jobs/71",
            200,
            r#"{"id": 71, "run_id": 9, "run_attempt": 2}"#,
        ),
        reply(
            "GET /repos/example/widgets/actions/runs/9",
            200,
            r#"{"id": 9, "run_attempt": 2, "status": "completed", "conclusion": "cancelled"}"#,
        ),
    ]);
    let stub = Stub::start(script);
    let h = harness(&stub, "fetch-cancelled-run");
    let checks = h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap().checks;
    assert_eq!(checks[0].state, CheckState::Failed);
    assert_eq!(checks[0].conclusion.as_deref(), Some("cancelled"));
}

/// Page `page` of attempt `attempt`'s jobs of `run`: (id, status, conclusion).
fn attempt_jobs(run: i64, attempt: u32, jobs: &[(i64, &str, &str)]) -> Reply {
    let jobs: Vec<String> = jobs
        .iter()
        .map(|(id, status, conclusion)| {
            format!(r#"{{"id": {id}, "status": "{status}", "conclusion": {conclusion}}}"#)
        })
        .collect();
    reply(
        &format!(
            "GET /repos/example/widgets/actions/runs/{run}/attempts/{attempt}/jobs?per_page=100&page=1"
        ),
        200,
        &format!(
            r#"{{"total_count": {}, "jobs": [{}]}}"#,
            jobs.len(),
            jobs.join(",")
        ),
    )
}

fn rerun_jobs_c1(stub: &Stub, test: &str, runs: &[RunAttempt]) -> Rerun {
    let h = harness(stub, test);
    h.code_host
        .rerun_failed_jobs(REPO, &CommitSha("c1".to_string()), runs)
        .unwrap()
}

fn failed_runs_c1(stub: &Stub, test: &str) -> FailedRuns {
    let h = harness(stub, test);
    h.code_host
        .failed_runs(REPO, &CommitSha("c1".to_string()))
        .unwrap()
}

/// fix_ci's flake rerun reruns a run wait_ci already reran: attempt 2 gets a
/// real request and becomes attempt 3 (t-994).
#[test]
fn rerun_failed_jobs_reruns_a_run_past_its_first_attempt() {
    let log = "test store::b ... FAILED\n";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        runs_on_c1(1, &[(1, 2, "completed", FAILURE)]),
        first_attempt_jobs(1, 1, &[(12, "completed", FAILURE)]),
        reply("GET /repos/example/widgets/actions/jobs/12/logs", 200, log),
        rerun_post(1, 201, "{}"),
    ]);
    let asked = [RunAttempt { run: 1, attempt: 2 }];
    assert_eq!(
        rerun_jobs_c1(&stub, "rerun-jobs", &asked),
        Rerun::Requested {
            runs: vec![RunAttempt { run: 1, attempt: 3 }],
            tests: vec!["store::b".to_string()],
        }
    );
    assert_eq!(
        posts(&stub),
        ["POST /repos/example/widgets/actions/runs/1/rerun-failed-jobs"]
    );
}

/// A run listed past the attempt asked of took the request already: it is
/// waited on, not asked again (t-994).
#[test]
fn rerun_failed_jobs_sends_nothing_for_a_run_past_the_attempt_asked_of() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        runs_on_c1(1, &[(1, 3, "in_progress", "null")]),
        first_attempt_jobs(1, 1, &[]),
    ]);
    let asked = [RunAttempt { run: 1, attempt: 2 }];
    let runs = vec![RunAttempt { run: 1, attempt: 3 }];
    assert_eq!(
        rerun_jobs_c1(&stub, "rerun-jobs-landed", &asked),
        Rerun::Requested {
            runs,
            tests: Vec::new()
        }
    );
    assert!(posts(&stub).is_empty());
}

/// A 422 because the run is already in progress counts as landed: the run is
/// read again and waited on at its attempt (t-994).
#[test]
fn a_422_on_a_run_already_in_progress_counts_as_landed() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        runs_on_c1(1, &[(1, 2, "completed", FAILURE)]),
        first_attempt_jobs(1, 1, &[]),
        rerun_post(1, 422, r#"{"message": "This workflow is already running"}"#),
        reply(
            "GET /repos/example/widgets/actions/runs/1",
            200,
            r#"{"id": 1, "run_attempt": 3, "status": "queued", "conclusion": null}"#,
        ),
    ]);
    let asked = [RunAttempt { run: 1, attempt: 2 }];
    let runs = vec![RunAttempt { run: 1, attempt: 3 }];
    assert_eq!(
        rerun_jobs_c1(&stub, "rerun-jobs-422", &asked),
        Rerun::Requested {
            runs,
            tests: Vec::new()
        }
    );
}

/// A real refusal parks: a 403 or 404, a 422 on a run still finished on the
/// attempt asked of, or a run not on the commit (t-994).
#[test]
fn rerun_failed_jobs_refused_by_github_is_refused() {
    for status in [403, 404, 422] {
        let mut replies = vec![
            installation(),
            token(1),
            runs_on_c1(1, &[(1, 2, "completed", FAILURE)]),
            first_attempt_jobs(1, 1, &[]),
            rerun_post(
                1,
                status,
                r#"{"message": "This workflow run cannot be rerun"}"#,
            ),
        ];
        if status == 422 {
            replies.push(reply(
                "GET /repos/example/widgets/actions/runs/1",
                200,
                r#"{"id": 1, "run_attempt": 2, "status": "completed", "conclusion": "failure"}"#,
            ));
        }
        let stub = Stub::start(replies);
        let asked = [RunAttempt { run: 1, attempt: 2 }];
        assert_eq!(
            rerun_jobs_c1(&stub, "rerun-jobs-refused", &asked),
            Rerun::Refused(format!("{status}: This workflow run cannot be rerun")),
            "{status}"
        );
    }
    let stub = Stub::start(vec![installation(), token(1), runs_on_c1(1, &[])]);
    let asked = [RunAttempt { run: 1, attempt: 2 }];
    assert_eq!(
        rerun_jobs_c1(&stub, "rerun-jobs-gone", &asked),
        Rerun::Refused("no CI run 1 on c1 to rerun".to_string())
    );
}

/// failed_runs names each failed run at its latest attempt, and waits while
/// an unfinished run already has a failed job (t-994).
#[test]
fn failed_runs_names_each_failed_run_at_its_latest_attempt() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        runs_on_c1(
            1,
            &[
                (1, 2, "completed", FAILURE),
                (2, 1, "completed", SUCCESS),
                (3, 1, "completed", r#""timed_out""#),
            ],
        ),
    ]);
    assert_eq!(
        failed_runs_c1(&stub, "failed-runs"),
        FailedRuns::Done(vec![
            RunAttempt { run: 1, attempt: 2 },
            RunAttempt { run: 3, attempt: 1 }
        ])
    );
    let stub = Stub::start(vec![
        installation(),
        token(1),
        runs_on_c1(1, &[(1, 2, "in_progress", "null")]),
        attempt_jobs(
            1,
            2,
            &[(21, "completed", FAILURE), (22, "in_progress", "null")],
        ),
    ]);
    assert_eq!(
        failed_runs_c1(&stub, "failed-runs-not-done"),
        FailedRuns::NotDone
    );
    assert!(posts(&stub).is_empty());
}
