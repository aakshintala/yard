//! The adapter against recorded GitHub answers. Each fixture under
//! `tests/fixtures/github/` is one real answer, trimmed to the fields the
//! adapter reads, with its status and where it came from. A replay serves
//! its fixtures in order, answers any other request with a 599 that fails
//! the call, and checks at the end that the adapter sent exactly the
//! requests the script names.

use std::path::Path;

use serde::Deserialize;

use super::*;
use crate::ports::github::{Mergeable, PrRead, PrWait};

#[derive(Deserialize)]
struct Fixture {
    /// Where the answer came from: a docs.github.com example, or the
    /// `gh api` read of this repo that recorded it.
    source: String,
    status: u16,
    /// Where a redirect points.
    location: Option<String>,
    /// A JSON answer, or a string for a plain-text one such as a job log.
    body: Value,
}

/// Fixture `name` as the answer to the request line `expect`.
fn recorded(expect: &str, name: &str) -> Reply {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/github")
        .join(name);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let fixture: Fixture =
        serde_json::from_str(&text).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let body = match fixture.body {
        Value::String(text) => text,
        json => json.to_string(),
    };
    let reply = reply(expect, fixture.status, &body);
    match fixture.location {
        Some(location) => reply.header("location", &location),
        None => reply,
    }
}

/// The recorded installation and token every first call as an App makes.
const AUTH: [(&str, &str); 2] = [
    (
        "GET /repos/example/widgets/installation",
        "installation.json",
    ),
    (
        "POST /app/installations/1/access_tokens",
        "access_token.json",
    ),
];

struct Replay {
    stub: Stub,
    expected: Vec<String>,
    h: Harness,
}

/// Serve the auth answers, then `script`: (request line, fixture).
fn replay(test: &str, script: &[(&str, &str)]) -> Replay {
    let script: Vec<(&str, &str)> = AUTH.iter().chain(script).copied().collect();
    let expected = script.iter().map(|(line, _)| line.to_string()).collect();
    let stub = Stub::start(
        script
            .iter()
            .map(|(line, name)| recorded(line, name))
            .collect(),
    );
    let h = harness(&stub, &format!("replay-{test}"));
    Replay { stub, expected, h }
}

impl Replay {
    /// Every scripted answer was asked for, in order, and nothing else.
    fn done(self) {
        assert_eq!(self.stub.lines(), self.expected);
    }
}

const PULLS_OPEN: &str = "GET /repos/example/widgets/pulls?state=open&head=example%3Ayard%2Ft-1";
const OPEN_HEAD: &str = "6e9524e661c5eb308338d016f77f90d121d88c6d";

fn checks_on(sha: &str, runs: &'static str, status: &'static str) -> [(String, &'static str); 2] {
    [
        (
            format!("GET /repos/example/widgets/commits/{sha}/check-runs?per_page=100&page=1"),
            runs,
        ),
        (
            format!("GET /repos/example/widgets/commits/{sha}/status?per_page=100&page=1"),
            status,
        ),
    ]
}

/// `fetch_pr` of #`pr` at `head`, with the check runs and statuses named.
fn fetch(
    test: &str,
    pr: i64,
    pull: &str,
    head: &str,
    runs: &'static str,
    status: &'static str,
) -> (Replay, PrSnapshot) {
    let read = format!("GET /repos/example/widgets/pulls/{pr}");
    let checks = checks_on(head, runs, status);
    let mut script = vec![(read.as_str(), pull)];
    script.extend(checks.iter().map(|(line, name)| (line.as_str(), *name)));
    let r = replay(test, &script);
    let snapshot = r.h.code_host.fetch_pr(REPO, PrNumber(pr)).unwrap();
    (r, snapshot)
}

fn passed(name: &str) -> Check {
    check(name, CheckState::Passed)
}

#[test]
fn open_pr_returns_the_open_pr_github_lists_for_the_branch() {
    let r = replay(
        "open-existing",
        &[
            (PULLS_OPEN, "pulls_open.json"),
            ("PATCH /repos/example/widgets/pulls/84", "pull_closed.json"),
        ],
    );
    assert_eq!(
        r.h.code_host.open_pr(&open_pr_request()).unwrap(),
        PrNumber(84)
    );
    r.done();
}

#[test]
fn open_pr_opens_one_when_github_lists_none() {
    let r = replay(
        "open-new",
        &[
            (PULLS_OPEN, "pulls_none.json"),
            ("POST /repos/example/widgets/pulls", "pull_created.json"),
        ],
    );
    assert_eq!(
        r.h.code_host.open_pr(&open_pr_request()).unwrap(),
        PrNumber(1347)
    );
    r.done();
}

#[test]
fn open_pr_that_github_says_already_exists_returns_the_existing_one() {
    let r = replay(
        "open-exists",
        &[
            (PULLS_OPEN, "pulls_none.json"),
            ("POST /repos/example/widgets/pulls", "pull_exists.json"),
            (PULLS_OPEN, "pulls_open.json"),
            ("PATCH /repos/example/widgets/pulls/84", "pull_closed.json"),
        ],
    );
    assert_eq!(
        r.h.code_host.open_pr(&open_pr_request()).unwrap(),
        PrNumber(84)
    );
    r.done();
}

#[test]
fn find_pr_returns_a_merged_pr_when_the_branch_has_no_open_one() {
    let r = replay(
        "find-merged",
        &[(
            "GET /repos/example/widgets/pulls?state=all&head=example%3Ayard%2Ft-1",
            "pulls_all_merged.json",
        )],
    );
    assert_eq!(
        r.h.code_host.find_pr(REPO, "yard/t-1", None).unwrap(),
        Some(PrNumber(78))
    );
    r.done();
}

#[test]
fn find_pr_drops_a_pr_created_before_the_ticket() {
    let r = replay(
        "find-old",
        &[(
            "GET /repos/example/widgets/pulls?state=all&head=example%3Ayard%2Ft-1",
            "pulls_all_merged.json",
        )],
    );
    let since = crate::store::parse_stamp("2026-12-02T23:21:00Z").unwrap();
    assert_eq!(
        r.h.code_host
            .find_pr(REPO, "yard/t-1", Some(since))
            .unwrap(),
        None
    );
    r.done();
}

#[test]
fn find_pr_keeps_a_pr_created_in_the_tickets_own_second() {
    let r = replay(
        "find-same-second",
        &[(
            "GET /repos/example/widgets/pulls?state=all&head=example%3Ayard%2Ft-1",
            "pulls_all_merged.json",
        )],
    );
    let since = crate::store::parse_stamp("2026-12-02T23:20:00Z").unwrap();
    let since = Timestamp(since.0 + 500);
    assert_eq!(
        r.h.code_host
            .find_pr(REPO, "yard/t-1", Some(since))
            .unwrap(),
        Some(PrNumber(78))
    );
    r.done();
}

#[test]
fn find_pr_rejects_missing_or_unreadable_creation_times_with_a_cutoff() {
    for fixture in [
        "pulls_missing_created_at.json",
        "pulls_invalid_created_at.json",
    ] {
        let r = replay(
            fixture,
            &[(
                "GET /repos/example/widgets/pulls?state=all&head=example%3Ayard%2Ft-1",
                fixture,
            )],
        );
        let error =
            r.h.code_host
                .find_pr(REPO, "yard/t-1", Some(Timestamp(1_500)))
                .unwrap_err();
        assert!(
            matches!(&error, PortError::Failed { port: "GitHub", message }
                if message == "PR #78 has no readable creation time"),
            "{error:?}"
        );
        r.done();
    }
}

#[test]
fn find_pr_filters_old_open_prs_before_selecting_open_else_latest() {
    let r = replay(
        "find-old-open",
        &[(
            "GET /repos/example/widgets/pulls?state=all&head=example%3Ayard%2Ft-1",
            "pulls_new_closed_old_open.json",
        )],
    );
    let since = crate::store::parse_stamp("2026-12-02T23:20:00Z").unwrap();
    assert_eq!(
        r.h.code_host
            .find_pr(REPO, "yard/t-1", Some(since))
            .unwrap(),
        Some(PrNumber(79))
    );
    r.done();
}

#[test]
fn an_open_pr_whose_mergeable_is_still_null_reads_open_and_unknown() {
    let (r, snapshot) = fetch(
        "read-open",
        84,
        "pull_open.json",
        OPEN_HEAD,
        "check_runs_passed.json",
        "status_none.json",
    );
    assert_eq!(
        snapshot,
        PrSnapshot {
            head: CommitSha(OPEN_HEAD.to_string()),
            state: PrState::Open,
            checks: vec![passed("check")],
            mergeable: Mergeable::Unknown,
            merge_commit: None,
            behind: false,
            draft: false,
        }
    );
    r.done();
}

#[test]
fn a_pr_merged_from_outside_reads_merged() {
    let head = "1580136f19781902625d21ce7d1294173b7edbaa";
    let (r, snapshot) = fetch(
        "read-merged",
        78,
        "pull_merged_outside.json",
        head,
        "check_runs_passed.json",
        "status_none.json",
    );
    assert_eq!(snapshot.state, PrState::Merged);
    assert_eq!(snapshot.head, CommitSha(head.to_string()));
    r.done();
}

#[test]
fn an_empty_check_list_just_after_a_push_means_wait() {
    let (r, snapshot) = fetch(
        "read-empty",
        84,
        "pull_open.json",
        OPEN_HEAD,
        "check_runs_empty.json",
        "status_none.json",
    );
    assert!(snapshot.checks.is_empty());
    assert_eq!(
        PrRead::judge(snapshot, &CommitSha(OPEN_HEAD.to_string())),
        PrRead::Wait(PrWait::NoChecks {
            mergeable: Mergeable::Unknown
        })
    );
    r.done();
}

const FAILED_HEAD: &str = "d8c0215d249adc680f05385320440619559d875b";

#[test]
fn a_failed_actions_check_carries_the_run_and_attempt_of_its_job() {
    let checks = checks_on(FAILED_HEAD, "check_runs_failed.json", "status_none.json");
    let r = replay(
        "check-failed",
        &[
            (checks[0].0.as_str(), checks[0].1),
            (checks[1].0.as_str(), checks[1].1),
            (
                "GET /repos/example/widgets/actions/jobs/143852742210",
                "job.json",
            ),
        ],
    );
    let read = r.h.code_host.checks(REPO, FAILED_HEAD).unwrap();
    let run = Some(RunAttempt {
        run: 46989628195,
        attempt: 1,
    });
    assert_eq!(
        read,
        [Check {
            name: "check".to_string(),
            state: CheckState::Failed,
            run,
            queued: false,
            platform: None,
            conclusion: CheckState::Failed.conclusion(),
        }]
    );
    r.done();
}

#[test]
fn a_failed_check_whose_job_github_cannot_find_has_no_run() {
    let checks = checks_on(FAILED_HEAD, "check_runs_failed.json", "status_none.json");
    let r = replay(
        "check-no-job",
        &[
            (checks[0].0.as_str(), checks[0].1),
            (checks[1].0.as_str(), checks[1].1),
            (
                "GET /repos/example/widgets/actions/jobs/143852742210",
                "job_missing.json",
            ),
        ],
    );
    let read = r.h.code_host.checks(REPO, FAILED_HEAD).unwrap();
    assert_eq!(read, [check("check", CheckState::Failed)]);
    r.done();
}

/// The head of main in the recorded reads of it.
const MAIN_HEAD: &str = "2765cacc2b7178e19ec4ae03cc8393e43c60a9db";

#[test]
fn base_ci_is_green_with_a_passed_check_and_the_review_status() {
    let checks = checks_on(MAIN_HEAD, "check_runs_passed.json", "status_reviewed.json");
    let mut script: Vec<(&str, &str)> = Vec::new();
    // Every push run on the head has finished (t-717), read before its checks.
    let runs = format!(
        "GET /repos/example/widgets/actions/runs?branch=main&event=push&head_sha={MAIN_HEAD}\
         &per_page=100&page=1"
    );
    script.extend([
        (
            "GET /repos/example/widgets/commits/main/status?per_page=1",
            "status_main_head.json",
        ),
        (runs.as_str(), "runs_main_head_finished.json"),
    ]);
    script.extend(checks.iter().map(|(l, n)| (l.as_str(), *n)));
    let r = replay("base-green", &script);
    assert_eq!(r.h.code_host.base_ci(REPO).unwrap(), BaseCi::Green);
    r.done();
}

#[test]
fn base_ci_is_pending_while_github_lists_no_checks() {
    let checks = checks_on(MAIN_HEAD, "check_runs_empty.json", "status_none.json");
    let runs = format!(
        "GET /repos/example/widgets/actions/runs?branch=main&event=push&head_sha={MAIN_HEAD}\
         &per_page=100&page=1"
    );
    let mut script: Vec<(&str, &str)> = vec![
        (
            "GET /repos/example/widgets/commits/main/status?per_page=1",
            "status_main_head.json",
        ),
        (runs.as_str(), "runs_main_head_finished.json"),
    ];
    script.extend(checks.iter().map(|(l, n)| (l.as_str(), *n)));
    let r = replay("base-empty", &script);
    assert_eq!(r.h.code_host.base_ci(REPO).unwrap(), BaseCi::Pending);
    r.done();
}

const RUN: &str = "46832897557";
const TEST_HEAD: &str = "0c9aa5d9eadbc7ad12e04b78df1544561152aa40";

/// The reads `rerun_failed` makes on a head whose one run failed a test.
fn rerun_reads() -> Vec<(String, &'static str)> {
    vec![
        (
            format!(
                "GET /repos/example/widgets/actions/runs?head_sha={TEST_HEAD}&per_page=100&page=1"
            ),
            "runs_failed.json",
        ),
        (
            format!(
                "GET /repos/example/widgets/actions/runs/{RUN}/attempts/1/jobs?per_page=100&page=1"
            ),
            "jobs_failed.json",
        ),
        (
            "GET /repos/example/widgets/actions/jobs/143294124188/logs".to_string(),
            "job_log_redirect.json",
        ),
        (
            "GET /blob/job-logs/143294124188".to_string(),
            "job_log_failed_test.json",
        ),
    ]
}

fn rerun(test: &str, answer: &'static str) -> Rerun {
    let mut script = rerun_reads();
    script.push((
        format!("POST /repos/example/widgets/actions/runs/{RUN}/rerun-failed-jobs"),
        answer,
    ));
    let script: Vec<(&str, &str)> = script.iter().map(|(l, n)| (l.as_str(), *n)).collect();
    let r = replay(test, &script);
    let rerun =
        r.h.code_host
            .rerun_failed(REPO, &CommitSha(TEST_HEAD.to_string()))
            .unwrap();
    r.done();
    rerun
}

#[test]
fn a_failed_run_is_rerun_and_the_test_its_log_names_is_returned() {
    assert_eq!(
        rerun("rerun", "rerun_requested.json"),
        Rerun::Requested {
            runs: vec![RunAttempt {
                run: 46832897557,
                attempt: 2,
            }],
            tests: vec!["ports::job_runner::live::tests::the_question_brief_is_short".to_string()],
        }
    );
}

#[test]
fn a_403_on_rerun_is_refused_with_github_s_message() {
    assert_eq!(
        rerun("rerun-403", "rerun_refused.json"),
        Rerun::Refused("403: Resource not accessible by integration".to_string())
    );
}

const MERGE: &str = "PUT /repos/example/widgets/pulls/72/merge";
const MERGE_HEAD: &str = "550c163ddf842297ef7c7acb8507c1bb90b2d9de";

fn merge(test: &str, answer: &str) -> Result<CommitSha, PortError> {
    let r = replay(test, &[(MERGE, answer)]);
    let merged = r.h.code_host.merge(
        REPO,
        PrNumber(72),
        &CommitSha(MERGE_HEAD.to_string()),
        &crate::ports::github::Squash::default(),
    );
    r.done();
    merged
}

#[test]
fn a_merge_returns_the_squash_commit() {
    assert_eq!(
        merge("merge", "merged.json").unwrap(),
        CommitSha("6dcb09b5b57875f334f61aebed695e2e4193db5e".to_string())
    );
}

#[test]
fn a_409_on_merge_is_a_moved_head_and_a_405_is_not_mergeable() {
    let moved = merge("merge-409", "merge_head_moved.json").unwrap_err();
    assert!(matches!(moved, PortError::HeadMoved { .. }), "{moved:?}");
    let blocked = merge("merge-405", "merge_not_mergeable.json").unwrap_err();
    assert!(
        matches!(blocked, PortError::NotMergeable { .. }),
        "{blocked:?}"
    );
}

#[test]
fn the_review_status_is_posted() {
    let line = format!("POST /repos/example/widgets/statuses/{MERGE_HEAD}");
    let r = replay("status", &[(line.as_str(), "status_posted.json")]);
    r.h.code_host
        .post_status(
            REPO,
            &CommitSha(MERGE_HEAD.to_string()),
            ReviewStatus::Approved,
        )
        .unwrap();
    r.done();
}

const COMMENTS: &str = "GET /repos/example/widgets/issues/74/comments?per_page=100&page=1";
const COMMENT: &str = "POST /repos/example/widgets/issues/74/comments";
const MARKER: &str = "<!-- yard:resolution t-21 -->";

#[test]
fn a_resolution_is_posted_on_an_issue_with_no_comments() {
    let r = replay(
        "resolve",
        &[
            (COMMENTS, "comments_none.json"),
            (COMMENT, "comment_posted.json"),
        ],
    );
    r.h.code_host
        .post_resolution(REPO, IssueNumber(74), MARKER, "Resolved by #78.")
        .unwrap();
    r.done();
}

#[test]
fn a_resolution_the_agents_app_already_posted_is_not_posted_again() {
    let r = replay("resolved", &[(COMMENTS, "comments_resolution.json")]);
    r.h.code_host
        .post_resolution(REPO, IssueNumber(74), MARKER, "Resolved by #78.")
        .unwrap();
    r.done();
}

#[test]
fn close_pr_comments_then_closes() {
    let r = replay(
        "close-pr",
        &[
            (
                "GET /repos/example/widgets/issues/48/comments?per_page=100&page=1",
                "comments_none.json",
            ),
            (
                "POST /repos/example/widgets/issues/48/comments",
                "comment_posted.json",
            ),
            ("PATCH /repos/example/widgets/pulls/48", "pull_closed.json"),
        ],
    );
    r.h.code_host
        .close_pr(
            REPO,
            PrNumber(48),
            "<!-- yard:pr-closed t-12 -->",
            "Closed.",
        )
        .unwrap();
    r.done();
}

#[test]
fn close_issue_closes_it() {
    let r = replay(
        "close-issue",
        &[(
            "PATCH /repos/example/widgets/issues/74",
            "issue_closed.json",
        )],
    );
    r.h.code_host
        .close_issue(REPO, IssueNumber(74), IssueClose::Completed)
        .unwrap();
    r.done();
}

/// Each fixture is one published or recorded answer, and says which: a
/// GitHub docs example or the `gh api` read that returned it.
#[test]
fn every_fixture_names_the_answer_it_records() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/github");
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let fixture: Fixture =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert!(
            fixture.source.starts_with("https://docs.github.com/")
                || fixture.source.starts_with("gh api "),
            "{}: {}",
            path.display(),
            fixture.source
        );
    }
}
