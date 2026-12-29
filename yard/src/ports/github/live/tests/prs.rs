//! Opening, reading, merging and closing PRs, and the notes posted on them.

use super::*;
use crate::ports::github::MergeMethod;

#[test]
fn open_pr_returns_the_branch_s_open_pr_and_sets_its_body() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            "GET /repos/example/widgets/pulls?state=open&head=example%3Ayard%2Ft-1",
            200,
            &format!("[{}]", pull(7, "open", "null", "c1")),
        ),
        reply("PATCH /repos/example/widgets/pulls/7", 200, "{}"),
    ]);
    let h = harness(&stub, "existing");

    assert_eq!(
        h.code_host.open_pr(&open_pr_request()).unwrap(),
        PrNumber(7)
    );
    // It opens nothing, and sets the request's body on the PR it found.
    assert_eq!(stub.sent().len(), 4);
    assert_eq!(stub.sent()[3].line, "PATCH /repos/example/widgets/pulls/7");
    assert!(stub.sent()[3].body.contains(&open_pr_request().body));
    let sent: Value = serde_json::from_str(&stub.sent()[3].body).unwrap();
    assert_eq!(sent["title"], open_pr_request().title);
    assert_eq!(jwt_claims(&stub.sent()[0].authorization)["iss"], "101");
}

#[test]
fn merged_pr_reads_the_title_and_body_of_the_pr_by_number_or_by_commit() {
    let sha = "0123456789abcdef0123456789abcdef01234567";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            "GET /repos/example/widgets/pulls/7",
            200,
            r#"{"title": "Faster delegate", "body": "Why.\n\n## For running work\nRestart."}"#,
        ),
        reply(
            &format!("GET /repos/example/widgets/commits/{sha}/pulls"),
            200,
            r#"[{"title": "Closed, not merged", "body": null, "merged_at": null},
                {"title": "Merged", "body": null, "merged_at": "2026-12-01T00:00:00Z"}]"#,
        ),
        reply(
            &format!("GET /repos/example/widgets/commits/{sha}/pulls"),
            200,
            "[]",
        ),
    ]);
    let h = harness(&stub, "merged-pr");
    let commit = CommitSha(sha.to_string());

    let by_number = h
        .code_host
        .merged_pr(REPO, &commit, Some(PrNumber(7)))
        .unwrap();
    assert_eq!(
        by_number.map(|text| (text.title, text.body)),
        Some((
            "Faster delegate".to_string(),
            "Why.\n\n## For running work\nRestart.".to_string()
        ))
    );
    let by_commit = h.code_host.merged_pr(REPO, &commit, None).unwrap().unwrap();
    assert_eq!(
        (by_commit.title.as_str(), by_commit.body.as_str()),
        ("Merged", "")
    );
    assert_eq!(h.code_host.merged_pr(REPO, &commit, None).unwrap(), None);
}

#[test]
fn set_pr_title_patches_the_pull_with_the_title() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply("PATCH /repos/example/widgets/pulls/7", 200, "{}"),
    ]);
    let h = harness(&stub, "set-title");

    h.code_host
        .set_pr_title(REPO, PrNumber(7), "A new title")
        .unwrap();
    let sent = &stub.sent()[2];
    assert_eq!(sent.line, "PATCH /repos/example/widgets/pulls/7");
    let body: Value = serde_json::from_str(&sent.body).unwrap();
    assert_eq!(body["title"], "A new title");
}

#[test]
fn open_pr_opens_a_pr_against_the_base_branch_when_there_is_none() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            "GET /repos/example/widgets/pulls?state=open&head=example%3Ayard%2Ft-1",
            200,
            "[]",
        ),
        reply(
            "POST /repos/example/widgets/pulls",
            201,
            &pull(8, "open", "null", "c1"),
        ),
    ]);
    let h = harness(&stub, "new-pr");

    assert_eq!(
        h.code_host.open_pr(&open_pr_request()).unwrap(),
        PrNumber(8)
    );
    let created: Value = serde_json::from_str(&stub.sent()[3].body).unwrap();
    assert_eq!(created["head"], "yard/t-1");
    assert_eq!(created["base"], "main");
    assert_eq!(created["title"], "t-1: widgets");
}

#[test]
fn fetch_pr_reads_the_head_the_state_and_both_kinds_of_check() {
    let mut script = vec![installation(), token(1)];
    script.extend(read(
        pull(7, "open", "null", "c1"),
        check_runs(&[
            ("build", "completed", r#""success""#),
            ("test", "in_progress", "null"),
            ("docs", "completed", r#""skipped""#),
        ]),
        statuses(&[("lint", "failure"), ("deploy", "pending")]),
    ));
    let merged = pull(7, "closed", r#""2026-12-01T12:00:00Z""#, "c1").replacen(
        '{',
        r#"{"merge_commit_sha": "m1", "#,
        1,
    );
    script.extend(read(
        merged,
        check_runs(&[("build", "completed", r#""timed_out""#)]),
        statuses(&[]),
    ));
    script.extend(read(
        pull(7, "closed", "null", "c1"),
        check_runs(&[]),
        statuses(&[]),
    ));
    let stub = Stub::start(script);
    let h = harness(&stub, "fetch");

    let open = h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap();
    assert_eq!(
        open,
        PrSnapshot {
            head: CommitSha("c1".to_string()),
            state: PrState::Open,
            checks: vec![
                check("build", CheckState::Passed),
                check("test", CheckState::Pending),
                // A skipped check run passes, and keeps its conclusion.
                Check {
                    conclusion: Some("skipped".to_string()),
                    ..check("docs", CheckState::Passed)
                },
                // A status has no conclusion: it never proves a fix.
                Check {
                    conclusion: None,
                    ..check("lint", CheckState::Failed)
                },
                check("deploy", CheckState::Pending),
            ],
            mergeable: Mergeable::Unknown,
            merge_commit: None,
            behind: false,
            draft: false,
        }
    );
    let merged = {
        let _reading = crate::ports::github::reader::reading("conductor::read_pr");
        h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap()
    };
    assert_eq!(merged.state, PrState::Merged);
    assert_eq!(
        merged.checks,
        [Check {
            conclusion: Some("timed_out".to_string()),
            ..check("build", CheckState::Failed)
        }]
    );
    assert_eq!(merged.merge_commit, Some(CommitSha("m1".to_string())));
    let closed = h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap();
    assert_eq!(closed.state, PrState::Closed);
    assert_eq!(closed.merge_commit, None);
    // The record names the caller on every route reached by each read.
    let calls = h.store.github_calls(Timestamp(0)).unwrap();
    let (pulls, others): (Vec<_>, Vec<_>) = calls
        .iter()
        .map(|(_, call)| {
            (
                call.route.ends_with("/{pull_number}"),
                call.caller.as_deref(),
            )
        })
        .partition(|(pull, _)| *pull);
    assert_eq!(
        pulls.iter().map(|(_, caller)| *caller).collect::<Vec<_>>(),
        [
            Some("fetch_pr"),
            Some("conductor::read_pr"),
            Some("fetch_pr")
        ]
    );
    assert!(
        others
            .iter()
            .any(|(_, caller)| *caller == Some("conductor::read_pr"))
    );
    assert!(others.iter().any(|(_, caller)| *caller == Some("fetch_pr")));
}

#[test]
fn fetch_pr_counts_an_in_progress_check_with_a_conclusion_as_finished() {
    let mut script = vec![installation(), token(1)];
    script.extend(read(
        pull(7, "open", "null", "c1"),
        check_runs(&[
            ("ok", "in_progress", r#""success""#),
            ("bad", "in_progress", r#""failure""#),
        ]),
        statuses(&[]),
    ));
    let stub = Stub::start(script);
    let h = harness(&stub, "fetch-in-progress-conclusion");

    let pr = h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap();
    let states: Vec<_> = pr
        .checks
        .iter()
        .map(|c| (c.name.as_str(), c.state))
        .collect();
    assert_eq!(
        states,
        [("ok", CheckState::Passed), ("bad", CheckState::Failed)]
    );
}

#[test]
fn fetch_pr_reads_the_mergeable_state_and_a_dirty_merge_state_as_a_conflict() {
    let mergeable =
        |fields: &str| pull(7, "open", "null", "c1").replacen('{', &format!("{{{fields}, "), 1);
    let cases = [
        (r#""mergeable": false"#, Mergeable::Conflicting),
        (r#""mergeable": null"#, Mergeable::Unknown),
        (r#""mergeable": true"#, Mergeable::Mergeable),
        (
            r#""mergeable": null, "mergeable_state": "dirty""#,
            Mergeable::Conflicting,
        ),
    ];
    let mut script = vec![installation(), token(1)];
    for (fields, _) in cases {
        script.extend(read(mergeable(fields), check_runs(&[]), statuses(&[])));
    }
    let stub = Stub::start(script);
    let h = harness(&stub, "mergeable");

    let seen: Vec<Mergeable> = cases
        .iter()
        .map(|_| h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap().mergeable)
        .collect();
    let wanted: Vec<Mergeable> = cases.iter().map(|(_, state)| *state).collect();
    assert_eq!(seen, wanted);
}

#[test]
fn merge_squashes_at_the_head_and_tells_a_moved_head_from_an_unmergeable_pr() {
    let merge = "PUT /repos/example/widgets/pulls/7/merge";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            merge,
            409,
            r#"{"message": "Head branch was modified. Review and try the merge again."}"#,
        ),
        reply(
            merge,
            405,
            r#"{"message": "Pull Request is not mergeable"}"#,
        ),
        reply(
            merge,
            200,
            r#"{"sha": "m1", "merged": true, "message": "Pull Request successfully merged"}"#,
        ),
    ]);
    let h = harness(&stub, "merge");
    let head = CommitSha("c1".to_string());
    let squash = Squash {
        title: "Widgets fit (#7)".to_string(),
        message: "Closes #3".to_string(),
        method: MergeMethod::Squash,
    };

    let moved = h
        .code_host
        .merge(REPO, PrNumber(7), &head, &squash)
        .unwrap_err();
    assert!(matches!(moved, PortError::HeadMoved { .. }), "{moved}");
    let blocked = h
        .code_host
        .merge(REPO, PrNumber(7), &head, &squash)
        .unwrap_err();
    assert!(
        matches!(blocked, PortError::NotMergeable { .. }),
        "{blocked}"
    );
    assert_eq!(
        h.code_host
            .merge(REPO, PrNumber(7), &head, &squash)
            .unwrap(),
        CommitSha("m1".to_string())
    );
    let sent: Value = serde_json::from_str(&stub.sent()[2].body).unwrap();
    assert_eq!(sent["sha"], "c1");
    assert_eq!(sent["merge_method"], "squash");
    assert_eq!(sent["commit_title"], "Widgets fit (#7)");
    assert_eq!(sent["commit_message"], "Closes #3");
}

#[test]
fn a_403_on_a_workflow_editing_merge_is_not_a_plain_failure() {
    // t-909: GitHub refuses the App's merge of a PR that edits
    // `.github/workflows/` with 403. The port gives it as `Failed`, which the
    // conductor reads as an unknown outcome or a pass error and retries.
    let merge = "PUT /repos/example/widgets/pulls/7/merge";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            merge,
            403,
            r#"{"message": "refusing to allow a GitHub App to create or update workflow `.github/workflows/ci.yml` without `workflows` permission"}"#,
        ),
    ]);
    let h = harness(&stub, "merge-403");
    let head = CommitSha("c1".to_string());
    let error = h
        .code_host
        .merge(REPO, PrNumber(7), &head, &Squash::default())
        .unwrap_err();
    assert!(
        matches!(error, PortError::WorkflowRefused { .. }),
        "{error}"
    );
}

#[test]
fn a_403_about_other_workflow_permissions_is_a_plain_failure() {
    let merge = "PUT /repos/example/widgets/pulls/7/merge";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            merge,
            403,
            r#"{"message": "workflow permissions are insufficient to access this repository"}"#,
        ),
    ]);
    let h = harness(&stub, "merge-403-other");
    let head = CommitSha("c1".to_string());
    let error = h
        .code_host
        .merge(REPO, PrNumber(7), &head, &Squash::default())
        .unwrap_err();
    assert!(matches!(error, PortError::Failed { .. }), "{error}");
}

#[test]
fn merge_sends_the_repos_merge_method() {
    let merge = "PUT /repos/example/widgets/pulls/7/merge";
    let merged = r#"{"sha": "m1", "merged": true, "message": "Pull Request successfully merged"}"#;
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(merge, 200, merged),
        reply(merge, 200, merged),
    ]);
    let h = harness(&stub, "merge-method");
    let head = CommitSha("c1".to_string());
    for method in [MergeMethod::Squash, MergeMethod::Merge] {
        let squash = Squash {
            title: "Widgets fit (#7)".to_string(),
            message: "Closes #3".to_string(),
            method,
        };
        h.code_host
            .merge(REPO, PrNumber(7), &head, &squash)
            .unwrap();
    }
    let sent: Vec<String> = stub.sent()[2..]
        .iter()
        .map(|request| {
            let body: Value = serde_json::from_str(&request.body).unwrap();
            body["merge_method"].as_str().unwrap().to_string()
        })
        .collect();
    assert_eq!(sent, ["squash", "merge"]);
}

#[test]
fn a_resolution_is_posted_with_its_marker_when_no_comment_carries_it() {
    let comments = "GET /repos/example/widgets/issues/9/comments?per_page=100&page=1";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            comments,
            200,
            r#"[{"id": 1, "body": "an outside comment"}, {"id": 2, "body": null}]"#,
        ),
        reply(
            "POST /repos/example/widgets/issues/9/comments",
            201,
            r#"{"id": 3}"#,
        ),
    ]);
    let h = harness(&stub, "post-resolution");
    h.code_host
        .post_resolution(REPO, IssueNumber(9), MARKER, "Resolved by #7.")
        .unwrap();
    let sent: Value = serde_json::from_str(&stub.sent()[3].body).unwrap();
    assert_eq!(sent["body"], format!("{MARKER}\n\nResolved by #7."));
}

#[test]
fn a_resolution_already_posted_on_a_later_page_is_not_posted_again() {
    let page =
        |n: u32| format!("GET /repos/example/widgets/issues/9/comments?per_page=100&page={n}");
    let full: Vec<String> = (0..100)
        .map(|n| format!(r#"{{"id": {n}, "body": "comment {n}"}}"#))
        .collect();
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(&page(1), 200, &format!("[{}]", full.join(","))),
        reply(
            &page(2),
            200,
            &serde_json::json!([{
                "id": 100,
                "user": { "login": "agents[bot]" },
                "body": format!("{MARKER}\n\nResolved.")
            }])
            .to_string(),
        ),
    ]);
    let h = harness(&stub, "post-resolution-again");
    h.code_host
        .post_resolution(REPO, IssueNumber(9), MARKER, "Resolved.")
        .unwrap();
    assert_eq!(stub.lines().len(), 4, "{:?}", stub.lines());
}

/// A marker anyone can write: the App's login is the only proof of who posted.
#[test]
fn a_forged_or_quoted_marker_does_not_suppress_the_note() {
    let comments = "GET /repos/example/widgets/issues/9/comments?per_page=100&page=1";
    let forged = serde_json::json!([
        // An outsider's comment that is exactly the marked note.
        { "id": 1, "user": { "login": "outsider" }, "body": format!("{MARKER}\n\nResolved.") },
        // The marker quoted inside a reply, by the outsider and by the App.
        { "id": 2, "user": { "login": "outsider" }, "body": format!("> {MARKER}\n\nno") },
        { "id": 3, "user": { "login": "agents[bot]" }, "body": format!("see\n{MARKER}") },
        // The reviewer App is not the agents App.
        { "id": 4, "user": { "login": "reviewer[bot]" }, "body": format!("{MARKER}\n\nx") },
        { "id": 5, "user": null, "body": MARKER },
    ]);
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(comments, 200, &forged.to_string()),
        reply(
            "POST /repos/example/widgets/issues/9/comments",
            201,
            r#"{"id": 6}"#,
        ),
    ]);
    let h = harness(&stub, "forged-marker");
    h.code_host
        .post_resolution(REPO, IssueNumber(9), MARKER, "Resolved by #7.")
        .unwrap();
    assert_eq!(stub.lines().len(), 4, "{:?}", stub.lines());
}

#[test]
fn close_pr_comments_with_its_marker_then_closes_the_pr() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            "GET /repos/example/widgets/issues/7/comments?per_page=100&page=1",
            200,
            "[]",
        ),
        reply(
            "POST /repos/example/widgets/issues/7/comments",
            201,
            r#"{"id": 3}"#,
        ),
        reply(
            "PATCH /repos/example/widgets/pulls/7",
            200,
            r#"{"number": 7, "state": "closed"}"#,
        ),
    ]);
    let h = harness(&stub, "close-pr");
    h.code_host
        .close_pr(
            REPO,
            PrNumber(7),
            "<!-- yard:pr-closed t-1 -->",
            "Closed without a merge: split.",
        )
        .unwrap();
    let comment: Value = serde_json::from_str(&stub.sent()[3].body).unwrap();
    assert_eq!(
        comment["body"],
        "<!-- yard:pr-closed t-1 -->\n\nClosed without a merge: split."
    );
    let closed: Value = serde_json::from_str(&stub.sent()[4].body).unwrap();
    assert_eq!(closed, serde_json::json!({"state": "closed"}));
}

#[test]
fn close_issue_patches_the_state_and_its_reason() {
    let close = "PATCH /repos/example/widgets/issues/9";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(close, 200, r#"{"number": 9, "state": "closed"}"#),
        reply(close, 200, r#"{"number": 9, "state": "closed"}"#),
        reply(
            close,
            403,
            r#"{"message": "Resource not accessible by integration"}"#,
        ),
    ]);
    let h = harness(&stub, "close-issue");
    h.code_host
        .close_issue(REPO, IssueNumber(9), IssueClose::Completed)
        .unwrap();
    h.code_host
        .close_issue(REPO, IssueNumber(9), IssueClose::NotPlanned)
        .unwrap();
    let error = h
        .code_host
        .close_issue(REPO, IssueNumber(9), IssueClose::Completed)
        .unwrap_err();
    assert!(error.to_string().contains("403"), "{error}");
    let sent: Vec<Value> = stub.sent()[2..4]
        .iter()
        .map(|sent| serde_json::from_str(&sent.body).unwrap())
        .collect();
    assert_eq!(
        sent[0],
        serde_json::json!({"state": "closed", "state_reason": "completed"})
    );
    assert_eq!(sent[1]["state_reason"], "not_planned");
}

/// One open PR of the list, with its head repo as `repo` (a full name, or
/// `null`).
fn listed_pull(number: i64, branch: &str, repo: &str) -> String {
    format!(
        r#"{{"number": {number}, "head": {{"sha": "sha{number}", "ref": "{branch}",
            "repo": {repo}}}}}"#
    )
}

#[test]
fn open_prs_lists_every_page_and_marks_a_head_outside_the_repo_a_fork() {
    let local = r#"{"full_name": "Example/Widgets"}"#;
    let fork = r#"{"full_name": "stranger/widgets"}"#;
    let mut first: Vec<String> = (1..=99).map(|n| listed_pull(n, "docs", local)).collect();
    first.push(listed_pull(100, "patch-1", fork));
    let list = "GET /repos/example/widgets/pulls?state=open&base=main&per_page=100";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            &format!("{list}&page=1"),
            200,
            &format!("[{}]", first.join(",")),
        ),
        reply(
            &format!("{list}&page=2"),
            200,
            &format!(
                "[{},{}]",
                listed_pull(101, "gone", "null"),
                listed_pull(102, "late", local)
            ),
        ),
    ]);
    let h = harness(&stub, "open-prs");

    let pulls = h.code_host.open_prs(REPO, "main").unwrap();

    assert_eq!(pulls.len(), 102);
    let by = |n: i64| {
        pulls
            .iter()
            .find(|pull| pull.number == PrNumber(n))
            .unwrap()
    };
    // Same repo, whatever the case of its name.
    assert!(!by(1).fork);
    assert_eq!(by(1).branch, "docs");
    assert_eq!(by(1).head, CommitSha("sha1".to_string()));
    // Another repo; a head repo GitHub no longer shows; a later page.
    assert!(by(100).fork);
    assert!(by(101).fork);
    assert!(!by(102).fork);
    assert_eq!(by(102).branch, "late");
}
