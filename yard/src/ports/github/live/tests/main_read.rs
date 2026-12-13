//! Reading CI on the head of the base branch (t-717): main is read from its
//! head's checks once every push run on the head has finished.

use super::*;

/// The commit main's head is at in these reads: 4d057ec2 of 12-13.
const HEAD: &str = "4d057ec2";

/// The answers one read of the head's checks takes.
fn base(runs: String, statuses_json: String) -> Vec<Reply> {
    vec![
        reply(
            "GET /repos/example/widgets/commits/main/check-runs?per_page=100&page=1",
            200,
            &runs,
        ),
        reply(
            "GET /repos/example/widgets/commits/main/status?per_page=100&page=1",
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

#[test]
fn base_ci_is_red_only_once_every_check_on_the_base_branch_finished() {
    let mut script = vec![installation(), token(1)];
    script.extend(base(
        check_runs(&[("test", "completed", r#""success""#)]),
        statuses(&[]),
    ));
    script.extend(push_runs(&["completed"]));
    script.extend(base(
        check_runs(&[("test", "completed", r#""success""#)]),
        statuses(&[("lint", "pending")]),
    ));
    script.extend(base(check_runs(&[]), statuses(&[])));
    script.extend(base(
        check_runs(&[
            ("test", "completed", r#""failure""#),
            ("lint", "in_progress", "null"),
        ]),
        statuses(&[]),
    ));
    script.extend(base(
        check_runs(&[
            ("test", "completed", r#""failure""#),
            ("lint", "completed", r#""success""#),
        ]),
        statuses(&[]),
    ));
    script.extend(push_runs(&["completed"]));
    let stub = Stub::start(script);
    let h = harness(&stub, "base");
    let answers: Vec<BaseCi> = (0..5).map(|_| h.github.base_ci(REPO).unwrap()).collect();
    use BaseCi::{Green, Pending, Red};
    assert_eq!(answers, [Green, Pending, Pending, Pending, Red]);
}

/// 12-13's shape: a push to main whose `yard` run waits for the run before
/// it lists only the `app` workflow's checks, all passed. That is pending,
/// not green. Once its run fails, main reads red; a later passing run reads
/// green.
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
        script.extend(base(queued.clone(), statuses(&[])));
        script.extend(push_runs(&["completed", status]));
    }
    script.extend(base(failed, statuses(&[])));
    script.extend(push_runs(&["completed", "completed"]));
    script.extend(base(passed, statuses(&[])));
    script.extend(push_runs(&["completed", "completed"]));
    let stub = Stub::start(script);
    let h = harness(&stub, "base-queued");
    let answers: Vec<BaseCi> = (0..6).map(|_| h.github.base_ci(REPO).unwrap()).collect();
    use BaseCi::{Green, Pending, Red};
    assert_eq!(answers, [Pending, Pending, Pending, Pending, Red, Green]);
    assert_eq!(stub.sent().len(), 2 + 6 * 4, "every scripted call was made");
}
