//! Issues: their state, the poll, writes, comments and labels.

use super::*;

#[test]
fn an_issue_state_reads_410_as_closed_and_404_as_an_error() {
    let answer = |status, body: &str| {
        let stub = Stub::start(vec![
            installation(),
            token(1),
            reply("GET /repos/example/widgets/issues/50", status, body),
        ]);
        let h = harness(&stub, "issue-state");
        h.code_host.issue_state(REPO, IssueNumber(50))
    };
    assert_eq!(
        answer(200, r#"{"state": "open"}"#).unwrap(),
        IssueState::Open
    );
    assert_eq!(
        answer(200, r#"{"state": "closed"}"#).unwrap(),
        IssueState::Closed
    );
    assert_eq!(
        answer(410, r#"{"message": "This issue was deleted"}"#).unwrap(),
        IssueState::Closed
    );
    let error = answer(404, r#"{"message": "Not Found"}"#)
        .unwrap_err()
        .to_string();
    assert!(error.contains("404") && error.contains("#50"), "{error}");
}

#[test]
fn issues_since_keeps_an_issue_when_an_earlier_issue_moves_between_pages() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let requests = AtomicUsize::new(0);
    let stub = Stub::serve(move |line| {
        if line.ends_with("/installation") {
            return installation();
        }
        if line.ends_with("/access_tokens") {
            return token(1);
        }
        let request = requests.fetch_add(1, Ordering::SeqCst);
        let issue = |number: u32, updated: &str| {
            serde_json::json!({
                "number": number, "title": "Issue", "body": "", "labels": [],
                "milestone": null, "user": {"login": "member"}, "state": "open",
                "updated_at": updated
            })
        };
        let items: Vec<Value> = match request {
            0 => (1..=100)
                .map(|n| issue(n, "2026-12-01T10:00:00Z"))
                .collect(),
            1 if line.contains("sort=created") && line.contains("page=2") => {
                vec![issue(101, "2026-12-01T10:00:10Z")]
            }
            _ => vec![issue(1, "2026-12-01T10:00:20Z")],
        };
        reply("", 200, &serde_json::to_string(&items).unwrap())
    });
    let h = harness(&stub, "moving-issues");
    let first = h.code_host.issues_since(REPO, None).unwrap();
    let cursor = first.iter().map(|p| p.updated_at.as_str()).max().unwrap();
    let second = h.code_host.issues_since(REPO, Some(cursor)).unwrap();
    assert!(
        first
            .iter()
            .chain(&second)
            .any(|p| p.issue.number == IssueNumber(101)),
        "issue 101, updated at 10:00:10, was missing from both reads"
    );
}

#[test]
fn issues_since_lists_every_state_by_update_and_leaves_out_pulls() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            "GET /repos/example/widgets/issues?state=all&sort=created&direction=asc\
             &since=2026-12-01T09%3A59%3A59Z&per_page=100&page=1",
            200,
            r#"[
                {"number": 3, "title": "Open", "body": null, "labels": [{"name": "yard"}],
                 "milestone": null, "user": {"login": "stranger"}, "state": "open",
                 "updated_at": "2026-12-01T10:00:00Z"},
                {"number": 4, "title": "A pull", "body": "", "labels": [], "milestone": null,
                 "user": {"login": "member"}, "pull_request": {}, "state": "open",
                 "updated_at": "2026-12-01T10:05:00Z"},
                {"number": 5, "title": "Shut", "body": "Done.", "labels": [],
                 "milestone": {"title": "v1"}, "user": {"login": "member"},
                 "state": "closed", "updated_at": "2026-12-01T10:10:00Z"}
            ]"#,
        ),
    ]);
    let h = harness(&stub, "issues-since");
    let polled = h
        .code_host
        .issues_since(REPO, Some("2026-12-01T10:00:00Z"))
        .unwrap();
    let read: Vec<(i64, IssueState, &str, Option<&str>)> = polled
        .iter()
        .map(|p| {
            (
                p.issue.number.0,
                p.state,
                p.updated_at.as_str(),
                p.issue.milestone.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        read,
        vec![
            (3, IssueState::Open, "2026-12-01T10:00:00Z", None),
            (5, IssueState::Closed, "2026-12-01T10:10:00Z", Some("v1")),
        ]
    );
    assert_eq!(polled[0].issue.author, "stranger");
    assert_eq!(polled[0].issue.labels, vec!["yard".to_string()]);
}

#[test]
fn create_and_write_issue_find_the_milestone_and_send_each_change() {
    let milestones = "GET /repos/example/widgets/milestones?state=all&per_page=100&page=1";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(milestones, 200, r#"[{"number": 2, "title": "v1"}]"#),
        reply(
            "POST /repos/example/widgets/issues",
            201,
            r#"{"number": 12}"#,
        ),
        reply(milestones, 200, r#"[{"number": 2, "title": "v1"}]"#),
        reply(
            "POST /repos/example/widgets/milestones",
            201,
            r#"{"number": 3, "title": "v2"}"#,
        ),
        reply(
            "PATCH /repos/example/widgets/issues/12",
            200,
            r#"{"number": 12}"#,
        ),
        reply("POST /repos/example/widgets/issues/12/labels", 200, "[]"),
        reply(
            "DELETE /repos/example/widgets/issues/12/labels/area%3Aold%20one",
            404,
            r#"{"message": "Label does not exist"}"#,
        ),
    ]);
    let h = harness(&stub, "create-write-issue");
    let number = h
        .code_host
        .create_issue(&NewIssue {
            repo: REPO.to_string(),
            title: "Made in yard".to_string(),
            body: "The body.".to_string(),
            labels: vec!["yard".to_string()],
            milestone: Some("v1".to_string()),
        })
        .unwrap();
    assert_eq!(number, IssueNumber(12));
    h.code_host
        .write_issue(
            REPO,
            number,
            &IssueWrite {
                title: Some("Renamed".to_string()),
                body: None,
                add_labels: vec!["bug".to_string()],
                remove_labels: vec!["area:old one".to_string()],
                milestone: Some(Some("v2".to_string())),
            },
        )
        .unwrap();
    let sent = stub.sent();
    let body = |n: usize| -> Value { serde_json::from_str(&sent[n].body).unwrap() };
    assert_eq!(
        body(3),
        serde_json::json!({"title": "Made in yard", "body": "The body.", "labels": ["yard"],
                           "milestone": 2})
    );
    assert_eq!(body(5), serde_json::json!({"title": "v2"}));
    assert_eq!(
        body(6),
        serde_json::json!({"title": "Renamed", "milestone": 3})
    );
    assert_eq!(body(7), serde_json::json!({"labels": ["bug"]}));
}

#[test]
fn only_a_milestone_whose_state_differs_is_closed_or_reopened() {
    let milestones = "GET /repos/example/widgets/milestones?state=all&per_page=100&page=1";
    let listed = r#"[{"number": 2, "title": "done", "state": "open"},
                     {"number": 3, "title": "again", "state": "closed"},
                     {"number": 4, "title": "same", "state": "closed"}]"#;
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(milestones, 200, listed),
        reply("PATCH /repos/example/widgets/milestones/2", 200, "{}"),
        reply("PATCH /repos/example/widgets/milestones/3", 200, "{}"),
    ]);
    let h = harness(&stub, "close-milestones");
    let closed = [
        ("done", true),
        ("again", false),
        ("same", true),
        ("none", true),
    ]
    .map(|(title, closed)| (title.to_string(), closed));
    let had = h
        .code_host
        .set_milestones_closed(REPO, &closed.into())
        .unwrap();
    assert_eq!(had, ["again", "done", "same"].map(String::from).into());
    let sent = stub.sent();
    assert_eq!(sent.len(), 5);
    let body = |n: usize| -> Value { serde_json::from_str(&sent[n].body).unwrap() };
    assert_eq!(body(3), serde_json::json!({"state": "closed"}));
    assert_eq!(body(4), serde_json::json!({"state": "open"}));
}

const EXPORT: &str = "<!-- yard:export t-1 -->";

/// The export's comment is found by its marker on the App's own comment,
/// edited in place when its text differs and left alone when it is the same.
#[test]
fn an_export_comment_is_edited_in_place_or_left_alone() {
    use crate::ports::github::CommentWrite;
    let comments = "GET /repos/example/widgets/issues/9/comments?per_page=100&page=1";
    let posted = serde_json::json!([
        { "id": 1, "user": { "login": "outsider" }, "body": format!("{EXPORT}\n\nforged") },
        { "id": 5, "user": { "login": "agents[bot]" }, "body": format!("{EXPORT}\n\nold") },
    ])
    .to_string();
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(comments, 200, &posted),
        reply("PATCH /repos/example/widgets/issues/comments/5", 200, "{}"),
        reply(comments, 200, &posted),
    ]);
    let h = harness(&stub, "export-comment");
    let wrote = h
        .code_host
        .upsert_comment(REPO, IssueNumber(9), EXPORT, "new");
    assert_eq!(wrote.unwrap(), CommentWrite::Edited);
    let sent: Value = serde_json::from_str(&stub.sent()[3].body).unwrap();
    assert_eq!(sent["body"], format!("{EXPORT}\n\nnew"));
    let same = h
        .code_host
        .upsert_comment(REPO, IssueNumber(9), EXPORT, "old");
    assert_eq!(same.unwrap(), CommentWrite::Unchanged);
    assert_eq!(stub.lines().len(), 5, "{:?}", stub.lines());
}

/// A label is added by name, and one the issue does not carry is removed
/// with success.
#[test]
fn a_process_label_is_added_and_a_missing_one_removed_quietly() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply("POST /repos/example/widgets/issues/9/labels", 200, "[]"),
        reply(
            "DELETE /repos/example/widgets/issues/9/labels/needs%20triage",
            404,
            r#"{"message": "Label does not exist"}"#,
        ),
    ]);
    let h = harness(&stub, "export-labels");
    h.code_host
        .add_label(REPO, IssueNumber(9), "blocked")
        .unwrap();
    h.code_host
        .remove_label(REPO, IssueNumber(9), "needs triage")
        .unwrap();
    let sent: Value = serde_json::from_str(&stub.sent()[2].body).unwrap();
    assert_eq!(sent["labels"], serde_json::json!(["blocked"]));
}

#[test]
fn the_poll_cursor_is_sent_one_second_early_across_a_year_boundary() {
    use crate::store::stamp_before;
    assert_eq!(
        stamp_before("2027-01-01T00:00:00Z", 1).as_deref(),
        Some("2026-12-31T23:59:59Z")
    );
    assert_eq!(
        stamp_before("2028-03-01T00:00:00Z", 1).as_deref(),
        Some("2028-02-29T23:59:59Z")
    );
    assert_eq!(stamp_before("000000000012", 1), None);
}

/// Order O7: a workflow's runs on a branch, each at its newest attempt, and
/// one attempt's jobs with their conclusions.
#[test]
fn workflow_runs_and_run_jobs_read_the_runs_of_a_workflow_on_a_branch_and_their_jobs() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            "GET /repos/example/widgets/actions/workflows/release.yml/runs?branch=main&per_page=20",
            200,
            r#"{"total_count": 2, "workflow_runs": [
                {"id": 9, "run_attempt": 2, "event": "schedule", "head_branch": "main",
                 "status": "completed", "conclusion": "success",
                 "created_at": "2026-12-09T02:00:00Z",
                 "html_url": "https://github.com/example/widgets/actions/runs/9"},
                {"id": 8, "run_attempt": 1, "event": "workflow_dispatch", "head_branch": "main",
                 "status": "in_progress", "conclusion": null,
                 "created_at": "2026-12-08T02:00:00Z",
                 "html_url": "https://github.com/example/widgets/actions/runs/8"}]}"#,
        ),
        reply(
            "GET /repos/example/widgets/actions/runs/9/attempts/2/jobs?per_page=100&page=1",
            200,
            r#"{"total_count": 2, "jobs": [
                {"id": 91, "name": "preflight", "status": "completed", "conclusion": "success"},
                {"id": 92, "name": "publish (linux)", "status": "completed", "conclusion": "skipped"}]}"#,
        ),
    ]);
    let h = harness(&stub, "workflow-runs");
    let runs = h
        .code_host
        .workflow_runs(REPO, "release.yml", "main")
        .unwrap();
    assert_eq!(
        runs,
        [
            super::super::super::WorkflowRun {
                id: 9,
                attempt: 2,
                event: "schedule".to_string(),
                branch: "main".to_string(),
                status: "completed".to_string(),
                conclusion: Some("success".to_string()),
                created_at: crate::store::parse_stamp("2026-12-09T02:00:00Z").unwrap(),
                url: "https://github.com/example/widgets/actions/runs/9".to_string(),
            },
            super::super::super::WorkflowRun {
                id: 8,
                attempt: 1,
                event: "workflow_dispatch".to_string(),
                branch: "main".to_string(),
                status: "in_progress".to_string(),
                conclusion: None,
                created_at: crate::store::parse_stamp("2026-12-08T02:00:00Z").unwrap(),
                url: "https://github.com/example/widgets/actions/runs/8".to_string(),
            },
        ]
    );
    let jobs = h
        .code_host
        .run_jobs(REPO, RunAttempt { run: 9, attempt: 2 })
        .unwrap();
    assert_eq!(
        jobs,
        [
            super::super::super::RunJob {
                name: "preflight".to_string(),
                conclusion: Some("success".to_string()),
                seconds: 0,
            },
            super::super::super::RunJob {
                name: "publish (linux)".to_string(),
                conclusion: Some("skipped".to_string()),
                seconds: 0,
            },
        ]
    );
}

#[test]
fn one_workflow_run_is_read_by_its_id_and_a_deleted_one_is_none() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            "GET /repos/example/widgets/actions/runs/9",
            200,
            r#"{"id": 9, "status": "completed", "conclusion": "cancelled",
                "created_at": "2026-12-09T02:00:00Z",
                "html_url": "https://github.com/example/widgets/actions/runs/9"}"#,
        ),
        reply(
            "GET /repos/example/widgets/actions/runs/8",
            404,
            r#"{"message": "Not Found"}"#,
        ),
    ]);
    let h = harness(&stub, "workflow-run");
    let run = h.code_host.workflow_run(REPO, 9).unwrap().unwrap();
    assert_eq!(run.conclusion.as_deref(), Some("cancelled"));
    assert_eq!(run.url, "https://github.com/example/widgets/actions/runs/9");
    assert_eq!(h.code_host.workflow_run(REPO, 8).unwrap(), None);
}

#[test]
fn an_import_does_not_ask_for_comments_once_per_closed_issue() {
    const CLOSED: usize = 300;
    let stub = Stub::serve(|line| {
        if line.ends_with("/installation") {
            return installation();
        }
        if line.ends_with("/access_tokens") {
            return token(1);
        }
        let page: usize = line
            .rsplit_once("&page=")
            .or_else(|| line.rsplit_once("?page="))
            .map_or(1, |(_, page)| {
                page.split('&').next().unwrap().parse().unwrap()
            });
        let comment = |n: usize| {
            format!(
                r#"{{"body": "note {n}", "user": {{"login": "member"}},
                    "issue_url": "https://api.github.com/repos/example/widgets/issues/{n}",
                    "html_url": "https://github.com/example/widgets/issues/{n}#issuecomment-{n}",
                    "created_at": "2026-12-01T10:00:00Z", "updated_at": "2026-12-01T10:00:00Z"}}"#
            )
        };
        let paged = |item: &dyn Fn(usize) -> String| {
            let items: Vec<String> = (1..=CLOSED)
                .skip((page - 1) * 100)
                .take(100)
                .map(item)
                .collect();
            format!("[{}]", items.join(","))
        };
        let body = if line.contains("/issues?state=open") {
            "[]".to_string()
        } else if line.contains("/issues?state=closed") {
            paged(&|n| {
                format!(
                    r#"{{"number": {n}, "title": "Old {n}", "body": "Done.", "labels": [],
                        "milestone": null, "user": {{"login": "member"}}, "comments": 1,
                        "state": "closed", "updated_at": "2026-12-01T10:00:00Z"}}"#
                )
            })
        } else if line.contains("/issues/comments?") {
            paged(&comment)
        } else if let Some((_, rest)) = line.split_once("/issues/") {
            let n = rest.split('/').next().unwrap().parse().unwrap();
            format!("[{}]", comment(n))
        } else {
            return reply("", 599, line);
        };
        reply("", 200, &body)
    });
    let h = harness(&stub, "import-comments");
    let config =
        crate::config::Config::parse(&crate::config::testing::full("yard.db"), Path::new("etc"))
            .unwrap();

    let plan = crate::import::plan(
        &h.store,
        &config,
        &h.code_host,
        REPO,
        &Default::default(),
        "surveyor",
    )
    .unwrap();

    // Each closed issue's body and its one comment.
    assert_eq!(plan.archive.iter().map(Vec::len).sum::<usize>(), 2 * CLOSED);
    let asked = stub
        .lines()
        .iter()
        .filter(|line| line.contains("/comments"))
        .count();
    assert!(
        asked < 10,
        "{asked} comment requests for {CLOSED} closed issues"
    );
}

#[test]
fn an_external_issue_read_gives_its_state_and_newest_comment() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            "GET /repos/other/tool/issues/8",
            200,
            r#"{"state": "closed", "pull_request": {"merged_at": "2026-12-01T10:00:00Z"}}"#,
        ),
        reply(
            "GET /repos/other/tool/issues/8/comments?per_page=100&page=1",
            200,
            r#"[
                {"user": {"login": "a"}, "body": "first", "html_url": "u1",
                 "created_at": "2026-12-01T09:00:00Z"},
                {"user": {"login": "b"}, "body": "last", "html_url": "u2",
                 "created_at": "2026-12-01T09:30:00Z"}
            ]"#,
        ),
    ]);
    let h = harness(&stub, "external-issue");
    let found = h
        .code_host
        .external_issue(REPO, "other/tool", IssueNumber(8))
        .unwrap();
    assert_eq!(found.state, crate::ports::github::ExternalState::Merged);
    assert_eq!(found.newest_comment.unwrap().url, "u2");
}
