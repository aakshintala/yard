//! Reading CI on the head of the base branch (t-717): main is read from its
//! head's checks once every push run on the head has finished.

use super::*;

/// The commit main's head is at in these reads: 4d057ec2 of 12-13.
const HEAD: &str = "4d057ec2";

/// The answers one read of the head's checks takes.
fn base(runs: String, statuses_json: String) -> Vec<Reply> {
    vec![
        reply(
            &format!("GET /repos/example/widgets/commits/{HEAD}/check-runs?per_page=100&page=1"),
            200,
            &runs,
        ),
        reply(
            &format!("GET /repos/example/widgets/commits/{HEAD}/status?per_page=100&page=1"),
            200,
            &statuses_json,
        ),
    ]
}

/// The answers the read of the head's push runs takes, each run given by
/// its status.
fn push_runs(status: &[&str]) -> Vec<Reply> {
    let runs: Vec<String> = status
        .iter()
        .map(|status| {
            let conclusion = match *status {
                "completed" => r#""failure""#,
                _ => "null",
            };
            format!(r#"{{"head_sha": "{HEAD}", "status": "{status}", "conclusion": {conclusion}}}"#)
        })
        .collect();
    vec![
        reply(
            "GET /repos/example/widgets/commits/main/status?per_page=1",
            200,
            &format!(r#"{{"sha": "{HEAD}", "state": "pending", "statuses": []}}"#),
        ),
        reply(
            &format!(
                "GET /repos/example/widgets/actions/runs?branch=main&event=push&head_sha={HEAD}\
                 &per_page=100&page=1"
            ),
            200,
            &format!(
                r#"{{"total_count": {}, "workflow_runs": [{}]}}"#,
                runs.len(),
                runs.join(",")
            ),
        ),
    ]
}

/// One read of the head: its push runs, then its checks.
fn read(status: &[&str], runs: String, statuses_json: String) -> Vec<Reply> {
    let mut script = push_runs(status);
    script.extend(base(runs, statuses_json));
    script
}

#[test]
fn base_ci_is_red_only_once_every_check_on_the_base_branch_finished() {
    let mut script = vec![installation(), token(1)];
    let done = ["completed"];
    script.extend(read(
        &done,
        check_runs(&[("test", "completed", r#""success""#)]),
        statuses(&[]),
    ));
    script.extend(read(
        &done,
        check_runs(&[("test", "completed", r#""success""#)]),
        statuses(&[("lint", "pending")]),
    ));
    script.extend(read(&done, check_runs(&[]), statuses(&[])));
    script.extend(read(
        &done,
        check_runs(&[
            ("test", "completed", r#""failure""#),
            ("lint", "in_progress", "null"),
        ]),
        statuses(&[]),
    ));
    script.extend(read(
        &done,
        check_runs(&[
            ("test", "completed", r#""failure""#),
            ("lint", "completed", r#""success""#),
        ]),
        statuses(&[]),
    ));
    let stub = Stub::start(script);
    let h = harness(&stub, "base");
    let answers: Vec<BaseCi> = (0..5).map(|_| h.code_host.base_ci(REPO).unwrap()).collect();
    use BaseCi::{Green, Pending, Red};
    assert_eq!(answers, [Green, Pending, Pending, Pending, Red]);
}

/// Checks listed before the head's push run is: all passed is not green, a
/// failure is still red.
#[test]
fn no_push_run_listed_on_the_head_yet_is_not_green() {
    let passed = check_runs(&[("app", "completed", r#""success""#)]);
    let failed = check_runs(&[("app", "completed", r#""failure""#)]);
    let mut script = vec![installation(), token(1)];
    script.extend(read(&[], passed, statuses(&[])));
    script.extend(read(&[], failed, statuses(&[])));
    let stub = Stub::start(script);
    let h = harness(&stub, "base-unlisted");
    let answers: Vec<BaseCi> = (0..2).map(|_| h.code_host.base_ci(REPO).unwrap()).collect();
    assert_eq!(answers, [BaseCi::Pending, BaseCi::Red]);
}

/// 12-13's shape: a push to main whose `yard` run waits for the run before
/// it lists only the `app` workflow's checks, all passed. That is pending,
/// not green. Once its run fails, main reads red; a later passing run reads
/// green. The checks are read after the runs, on the runs' commit.
#[test]
fn a_push_run_on_main_that_waits_its_turn_keeps_main_pending_until_it_ends() {
    let queued = check_runs(&[
        ("app", "completed", r#""success""#),
        ("platform", "completed", r#""success""#),
    ]);
    let failed = check_runs(&[
        ("app", "completed", r#""success""#),
        ("platform", "completed", r#""success""#),
        ("check", "completed", r#""failure""#),
        ("check-macos", "completed", r#""cancelled""#),
    ]);
    let passed = check_runs(&[
        ("app", "completed", r#""success""#),
        ("platform", "completed", r#""success""#),
        ("check", "completed", r#""success""#),
        ("check-macos", "completed", r#""success""#),
    ]);
    let mut script = vec![installation(), token(1)];
    // GitHub names a run that waits on its concurrency group `pending`.
    for status in ["pending", "queued", "waiting", "in_progress"] {
        script.extend(read(&["completed", status], queued.clone(), statuses(&[])));
    }
    script.extend(read(&["completed", "completed"], failed, statuses(&[])));
    script.extend(read(&["completed", "completed"], passed, statuses(&[])));
    let stub = Stub::start(script);
    let h = harness(&stub, "base-queued");
    let answers: Vec<BaseCi> = (0..6).map(|_| h.code_host.base_ci(REPO).unwrap()).collect();
    use BaseCi::{Green, Pending, Red};
    assert_eq!(answers, [Pending, Pending, Pending, Pending, Red, Green]);
    assert_eq!(stub.sent().len(), 2 + 6 * 4, "every scripted call was made");
}

/// A failed check on a head whose push run has not finished is not read as
/// main's failure: the dispatcher would take it for the whole of main's
/// state and could release a red main on an outside failure.
#[test]
fn the_failed_checks_of_main_are_read_once_its_push_runs_finished() {
    let failed = check_runs(&[
        ("app", "completed", r#""failure""#),
        ("check", "completed", r#""success""#),
    ]);
    let mut script = vec![installation(), token(1)];
    let mut waiting = push_runs(&["completed", "pending"]);
    script.append(&mut waiting);
    script.extend(read(&["completed"], failed, statuses(&[])));
    let stub = Stub::start(script);
    let h = harness(&stub, "base-failed");
    let waiting = h.code_host.base_failed(REPO).unwrap();
    assert!(waiting.is_empty(), "{waiting:?}");
    let names: Vec<String> = h
        .code_host
        .base_failed(REPO)
        .unwrap()
        .into_iter()
        .map(|check| check.name)
        .collect();
    assert_eq!(names, ["app"]);
}

/// A commit's push runs, each given by status and conclusion.
fn commit_runs(commit: &str, runs: &[(&str, &str)]) -> Reply {
    let runs: Vec<String> = runs
        .iter()
        .map(|(status, conclusion)| {
            format!(
                r#"{{"head_sha": "{commit}", "name": "yard", "status": "{status}", "conclusion": {conclusion}}}"#
            )
        })
        .collect();
    reply(
        &format!(
            "GET /repos/example/widgets/actions/runs?branch=main&event=push&head_sha={commit}\
             &per_page=100&page=1"
        ),
        200,
        &format!(
            r#"{{"total_count": {}, "workflow_runs": [{}]}}"#,
            runs.len(),
            runs.join(",")
        ),
    )
}

/// `yard deploy pick` (t-555): green only when every push run completed
/// with success and the checks passed; never waits on what is running.
#[test]
fn a_commit_is_green_only_once_its_full_run_completed_with_success() {
    use crate::ports::github::CommitCi::{Ended, Green, Missing, Running};
    let ok = r#""success""#;
    let mut script = vec![installation(), token(1)];
    script.push(commit_runs(HEAD, &[("completed", ok)]));
    script.extend(base(
        check_runs(&[("test", "completed", ok)]),
        statuses(&[]),
    ));
    script.push(commit_runs(
        HEAD,
        &[("completed", ok), ("in_progress", "null")],
    ));
    script.push(commit_runs(HEAD, &[("completed", r#""cancelled""#)]));
    script.push(commit_runs(HEAD, &[]));
    // Only the app's workflow has run: its pass is not the full suite's.
    script.push(reply(
        &format!(
            "GET /repos/example/widgets/actions/runs?branch=main&event=push&head_sha={HEAD}\
             &per_page=100&page=1"
        ),
        200,
        &format!(
            r#"{{"total_count": 1, "workflow_runs": [{{"head_sha": "{HEAD}", "name": "app", "status": "completed", "conclusion": "success"}}]}}"#
        ),
    ));
    script.push(commit_runs(HEAD, &[("completed", ok)]));
    script.extend(base(
        check_runs(&[("test", "completed", r#""failure""#)]),
        statuses(&[]),
    ));
    let stub = Stub::start(script);
    let h = harness(&stub, "commit-ci");
    let answers: Vec<_> = (0..6)
        .map(|_| h.code_host.commit_ci(REPO, HEAD).unwrap())
        .collect();
    assert_eq!(
        answers,
        [
            Green,
            Running("in_progress".into()),
            Ended("cancelled".into()),
            Missing,
            Missing,
            Ended("failure (test)".into()),
        ]
    );
}

#[test]
fn the_base_branch_commits_are_listed_newest_first() {
    let script = vec![
        installation(),
        token(1),
        reply(
            "GET /repos/example/widgets/commits?sha=main&per_page=2",
            200,
            r#"[{"sha": "bbbb"}, {"sha": "aaaa"}]"#,
        ),
    ];
    let stub = Stub::start(script);
    let h = harness(&stub, "base-commits");
    let listed = h.code_host.base_commits(REPO, 2).unwrap();
    assert_eq!(listed, [CommitSha("bbbb".into()), CommitSha("aaaa".into())]);
}

/// The last green commit is read by the counted checks (t-552): a failed
/// check outside them does not make a commit red, a failed counted one does,
/// and a run still going is pending. Any workflow name will do.
#[test]
fn a_commit_is_green_by_its_counted_checks_only() {
    let ok = r#""success""#;
    let failed = r#""failure""#;
    let counted = ["test".to_string()];
    let mut script = vec![installation(), token(1)];
    // An outside failed check, a differently named workflow.
    script.push(commit_runs(HEAD, &[("completed", ok)]));
    script.extend(base(
        check_runs(&[("test", "completed", ok), ("lint", "completed", failed)]),
        statuses(&[]),
    ));
    // A counted failure.
    script.push(commit_runs(HEAD, &[("completed", ok)]));
    script.extend(base(
        check_runs(&[("test", "completed", failed)]),
        statuses(&[]),
    ));
    // A run going.
    script.push(commit_runs(HEAD, &[("in_progress", "null")]));
    let stub = Stub::start(script);
    let h = harness(&stub, "commit-main-state");
    let states: Vec<_> = (0..3)
        .map(|_| h.code_host.commit_main_state(REPO, HEAD, &counted).unwrap())
        .collect();
    assert_eq!(states, [BaseCi::Green, BaseCi::Red, BaseCi::Pending]);
}

/// One page of the comparison of `from` with main's head: `status`, and the
/// commits after it, oldest first.
fn compared(from: &str, page: usize, status: &str, commits: &[String]) -> Reply {
    let commits: Vec<String> = commits
        .iter()
        .map(|sha| format!(r#"{{"sha": "{sha}"}}"#))
        .collect();
    reply(
        &format!("GET /repos/example/widgets/compare/{from}...{HEAD}?per_page=100&page={page}"),
        200,
        &format!(
            r#"{{"status": "{status}", "base_commit": {{"sha": "{from}00"}}, "commits": [{}]}}"#,
            commits.join(",")
        ),
    )
}

/// The read of the head the comparison is made with.
fn head() -> Reply {
    push_runs(&[]).remove(0)
}

/// A wait on main reads every commit since its own, over pages, and none of
/// a history that no longer holds it (t-1581).
#[test]
fn main_is_read_back_to_a_commit_it_still_holds() {
    let after: Vec<String> = (0..101).map(|n| format!("c{n}")).collect();
    let script = vec![
        installation(),
        token(1),
        head(),
        compared("aaaaaaa", 1, "ahead", &after[..100]),
        compared("aaaaaaa", 2, "ahead", &after[100..]),
        head(),
        compared("aaaaaaa", 1, "identical", &[]),
        head(),
        compared("aaaaaaa", 1, "diverged", &after[..1]),
        head(),
        reply(
            &format!("GET /repos/example/widgets/compare/aaaaaaa...{HEAD}?per_page=100&page=1"),
            404,
            r#"{"message": "Not Found"}"#,
        ),
    ];
    let stub = Stub::start(script);
    let h = harness(&stub, "base-commits-from");
    let read = || h.code_host.base_commits_from(REPO, "aaaaaaa").unwrap();
    let waited = CommitSha("aaaaaaa00".into());
    let mut all: Vec<CommitSha> = after.into_iter().rev().map(CommitSha).collect();
    all.push(waited.clone());
    assert_eq!(read(), Some(all));
    assert_eq!(read(), Some(vec![waited]));
    assert_eq!(read(), None);
    assert_eq!(read(), None);
}

/// Main has not passed for a wait while a counted check is missing: its
/// push run may not exist yet (t-1581).
#[test]
fn a_wait_on_main_needs_every_counted_check() {
    let ok = r#""success""#;
    let counted = ["test".to_string(), "lint".to_string()];
    let mut script = vec![installation(), token(1)];
    for checks in [
        &[("test", "completed", ok)][..],
        &[("test", "completed", ok), ("lint", "completed", ok)],
    ] {
        script.push(head());
        script.push(reply(
            &format!("GET /repos/example/widgets/compare/{HEAD}...{HEAD}?per_page=100&page=1"),
            200,
            &format!(
                r#"{{"status": "identical", "base_commit": {{"sha": "{HEAD}"}}, "commits": []}}"#
            ),
        ));
        script.push(commit_runs(HEAD, &[("completed", ok)]));
        script.extend(base(check_runs(checks), statuses(&[])));
    }
    let stub = Stub::start(script);
    let h = harness(&stub, "main-passed");
    let green = || {
        crate::conductor::main_since(&h.code_host, REPO, &[HEAD], &counted)
            .unwrap()
            .remove(0)
            .green
    };
    assert_eq!(green(), None);
    assert_eq!(green(), Some(CommitSha(HEAD.into())));
}

/// The failed checks of an older commit of main are read from that commit's
/// own checks, each once, with no push run read (order.md section 4).
#[test]
fn the_failed_checks_of_one_commit_are_read_from_its_own_checks() {
    let failed = r#""failure""#;
    let ok = r#""success""#;
    let mut script = vec![installation(), token(1)];
    script.extend(base(
        check_runs(&[
            ("test", "completed", failed),
            ("lint", "completed", ok),
            ("test", "completed", failed),
        ]),
        statuses(&[]),
    ));
    let stub = Stub::start(script);
    let h = harness(&stub, "commit-failed");
    let names: Vec<String> = h
        .code_host
        .commit_failed(REPO, HEAD)
        .unwrap()
        .into_iter()
        .map(|check| check.name)
        .collect();
    assert_eq!(names, ["test"]);
}

/// The Mac tests run on a timer (t-2337): an unfinished `check-macos` holds
/// no commit back, a failed one does, and only a success counts as passed.
/// Every `check-macos` run of the head, each `(id, suite, conclusion)`.
fn mac_runs(runs: &[(i64, i64, &str)]) -> Reply {
    mac_runs_page(1, runs)
}

fn mac_runs_page(page: u32, runs: &[(i64, i64, &str)]) -> Reply {
    let runs: Vec<String> = runs
        .iter()
        .map(|(id, suite, conclusion)| {
            format!(
                r#"{{"id": {id}, "name": "check-macos", "status": "completed",
                    "conclusion": {conclusion}, "check_suite": {{"id": {suite}}}}}"#
            )
        })
        .collect();
    reply(
        &format!(
            "GET /repos/example/widgets/commits/{HEAD}/check-runs\
             ?check_name=check-macos&filter=all&per_page=100&page={page}"
        ),
        200,
        &format!(r#"{{"check_runs": [{}]}}"#, runs.join(",")),
    )
}

#[test]
fn an_unfinished_mac_check_holds_no_commit_and_a_failed_one_does() {
    use crate::ports::github::CommitCi::{Ended, Green};
    let (ok, failed, skipped) = (r#""success""#, r#""failure""#, r#""skipped""#);
    let mut script = vec![installation(), token(1)];
    // The latest runs show the unfinished check, then only a skipped one.
    for (status, conclusion, every) in [
        ("in_progress", "null", vec![(1, 1, "null")]),
        ("completed", skipped, vec![(1, 1, failed), (2, 2, skipped)]),
    ] {
        script.push(commit_runs(HEAD, &[("completed", ok)]));
        script.extend(base(
            check_runs(&[
                ("test", "completed", ok),
                ("check-macos", status, conclusion),
            ]),
            statuses(&[]),
        ));
        script.push(mac_runs(&every));
    }
    script.push(mac_runs(&[(1, 1, ok), (2, 2, skipped)]));
    script.push(mac_runs(&[(1, 1, skipped)]));
    // A full page: the success is on the next.
    let full: Vec<_> = (100..200).map(|id| (id, id, skipped)).collect();
    script.push(mac_runs(&full));
    script.push(mac_runs_page(2, &[(1, 1, ok)]));
    let stub = Stub::start(script);
    let h = harness(&stub, "commit-mac-check");
    let commit = || h.code_host.commit_ci(REPO, HEAD).unwrap();
    assert_eq!(commit(), Green);
    assert_eq!(commit(), Ended("failure (check-macos)".into()));
    let passed = || {
        h.code_host
            .commit_check_passed(REPO, HEAD, "check-macos")
            .unwrap()
    };
    assert!(passed());
    assert!(!passed());
    assert!(passed());
}
