use super::*;

use yard::config::{CiVerdict, CiVerdictGate, FlakePolicy, TestJob};
use yard::ports::github::{CommitCi, CommitRun, RunAttempt};

// The `yard/ci` verdict (`docs/design/ci-throughput.md`, section 1) as the
// conductor reads it: forgiven failures pass, and each read judges again
// against main's list then.

const JOB: &str = "test (linux)";
const ARTIFACT: &str = "yard-junit-linux";
const BINARY: &str = "yard::end_to_end";

fn gate() -> CiVerdictGate {
    CiVerdictGate {
        mode: CiVerdict::KnownFailing,
        test_jobs: vec![TestJob {
            job: JOB.to_string(),
            artifact: ARTIFACT.to_string(),
            parts: vec![],
        }],
    }
}

pub(super) fn verdict_conductor(world: &World) -> Conductor<'_> {
    let mut conductor = world.conductor("lane-a");
    let gate = gate();
    conductor.repo_mut().ci_verdict = Some(gate.mode);
    conductor.repo_mut().ci_test_jobs = gate.test_jobs;
    conductor
}

/// Run `run` on `commit`, completed as `conclusion`, its test job's artifact
/// failing the tests in `failed` and passing `widget::holds_three`, and
/// `widget::holds_four` unless it is in `failed`.
pub(super) fn put_run(world: &World, commit: &str, run: i64, event: &str, failed: &[&str]) {
    put_run_at(
        &world.code_host,
        commit,
        RunAttempt { run, attempt: 1 },
        event,
        failed,
        &[],
    );
}

/// [`put_run`] at an attempt, with `flaky` tests that passed on nextest's retry.
fn put_run_at(
    github: &FakeCodeHost,
    commit: &str,
    at: RunAttempt,
    event: &str,
    failed: &[&str],
    flaky: &[&str],
) {
    let conclusion = if failed.is_empty() {
        "success"
    } else {
        "failure"
    };
    github.put_commit_run(
        commit,
        CommitRun {
            workflow: "yard".to_string(),
            run: at,
            event: event.to_string(),
            status: "completed".to_string(),
            conclusion: Some(conclusion.to_string()),
        },
    );
    github.set_run_jobs(at, &[(JOB, conclusion)]);
    let mut cases = String::from(
        "    <testcase name=\"widget::holds_three\" classname=\"yard::end_to_end\"></testcase>\n",
    );
    if ![failed, flaky].concat().contains(&"widget::holds_four") {
        cases.push_str(
            "    <testcase name=\"widget::holds_four\" classname=\"yard::end_to_end\"></testcase>\n",
        );
    }
    for test in failed {
        cases.push_str(&format!(
            "    <testcase name=\"{test}\" classname=\"{BINARY}\"><failure type=\"test failure\">panicked</failure></testcase>\n"
        ));
    }
    for test in flaky {
        cases.push_str(&format!(
            "    <testcase name=\"{test}\" classname=\"{BINARY}\"><flakyFailure type=\"test failure\"/></testcase>\n"
        ));
    }
    let junit = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites name=\"nextest-run\">\n  <testsuite name=\"{BINARY}\">\n{cases}  </testsuite>\n</testsuites>\n"
    );
    let binaries = format!(
        r#"{{"rust-build-meta": {{}}, "rust-binaries": {{"{BINARY}": {{"binary-id": "{BINARY}", "binary-name": "end_to_end", "kind": "test", "build-platform": "target"}}}}}}"#
    );
    github.put_artifact(
        at,
        ARTIFACT,
        &[
            ("junit.xml", junit.as_str()),
            ("binaries.json", binaries.as_str()),
        ],
    );
}

/// main at `head`, decided, failing `failed`.
pub(super) fn main_at(world: &World, head: &str, run: i64, failed: &[&str]) {
    let ci = if failed.is_empty() {
        CommitCi::Green
    } else {
        CommitCi::Ended("failure".to_string())
    };
    world.code_host.set_history(vec![(sha(head), ci)]);
    put_run(world, head, run, "push", failed);
}

/// The PR at `c1` with its test job failed on run 1, failing `failed`.
fn pr_failing(world: &World, failed: &[&str]) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            on: Wait::ChecksPending,
            ..
        }
    ));
    let mut snapshot = FakeCodeHost::snapshot(&sha("c1"), CheckState::Failed);
    snapshot.checks[0].name = JOB.to_string();
    world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
    put_run(world, "c1", 1, "pull_request", failed);
    ticket
}

pub(super) fn statuses(world: &World) -> Vec<(String, String)> {
    world
        .code_host
        .ci_statuses()
        .into_iter()
        .map(|(head, state, _)| (head.0, state))
        .collect()
}

fn put_build_failure(github: &FakeCodeHost, at: RunAttempt, test: &str, flaky: bool) {
    let tag = if flaky { "flakyFailure" } else { "failure" };
    let junit = format!(
        "<testsuites><testsuite name=\"{BINARY}\"><testcase name=\"{test}\"><{tag}>yard did not build: error: could not compile</{tag}></testcase></testsuite></testsuites>"
    );
    let binaries = format!(
        r#"{{"rust-build-meta": {{}}, "rust-binaries": {{"{BINARY}": {{"binary-id": "{BINARY}", "binary-name": "end_to_end", "kind": "test", "build-platform": "target"}}}}}}"#
    );
    github.put_artifact(
        at,
        ARTIFACT,
        &[("junit.xml", &junit), ("binaries.json", &binaries)],
    );
}

#[test]
fn waiting_prs_share_main_run_lists_with_cancelled_commits() {
    let world = World::new();
    main_at(&world, "decided", 9, &[]);
    world.code_host.set_history(vec![
        (sha("newer"), CommitCi::Ended("cancelled".into())),
        (sha("older"), CommitCi::Ended("cancelled".into())),
        (sha("decided"), CommitCi::Green),
    ]);
    for (commit, id) in [("newer", 10), ("older", 11)] {
        world.code_host.put_commit_run(
            commit,
            CommitRun {
                workflow: "yard".into(),
                run: RunAttempt {
                    run: id,
                    attempt: 1,
                },
                event: "push".into(),
                status: "completed".into(),
                conclusion: Some("cancelled".into()),
            },
        );
    }
    let first = pr_failing(&world, &["widget::holds_four"]);
    let second = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    assert!(matches!(
        world.run(second).outcome,
        Outcome::Wait {
            on: Wait::ChecksPending,
            ..
        }
    ));
    let mut snapshot = FakeCodeHost::snapshot(&sha("c1"), CheckState::Failed);
    snapshot.checks[0].name = JOB.to_string();
    world.code_host.set_pr(PrNumber(2), snapshot).unwrap();
    let conductor = verdict_conductor(&world);
    conductor.run(first).unwrap();
    conductor.run(second).unwrap();
    for commit in ["newer", "older", "decided"] {
        assert_eq!(world.code_host.commit_run_reads(commit), 1, "{commit}");
    }
}

#[test]
fn build_failed_nextest_retry_is_not_sighted_or_in_failed_runs() {
    let world = World::new();
    main_at(&world, "main", 9, &[]);
    let ticket = pr_failing(&world, &[]);
    let at = RunAttempt { run: 1, attempt: 1 };
    put_run_at(
        &world.code_host,
        "c1",
        at,
        "pull_request",
        &[],
        &["widget::build"],
    );
    put_build_failure(&world.code_host, at, "widget::build", true);
    verdict_conductor(&world).run(ticket).unwrap();
    let events = world.store.events(ticket).unwrap();
    let verdict = events
        .iter()
        .find(|event| event.name == "verdict.posted")
        .unwrap();
    assert!(verdict.payload["failed_in"].as_array().unwrap().is_empty());
    assert_eq!(
        verdict.payload["failures"]["build_failed"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(!events.iter().any(|event| {
        event.name == "flake.seen"
            && event.payload["test"]
                .as_str()
                .unwrap_or("")
                .contains("widget::build")
    }));
}

#[test]
fn a_build_failed_test_is_not_sighted_when_ci_rerun_passes() {
    let world = World::new();
    main_at(&world, "main", 9, &[]);
    let ticket = pr_failing(&world, &["widget::build"]);
    world
        .code_host
        .set_failed_tests(&sha("c1"), &["widget::build", "widget::ordinary"]);
    put_build_failure(
        &world.code_host,
        RunAttempt { run: 1, attempt: 1 },
        "widget::build",
        false,
    );
    let conductor = verdict_conductor(&world);
    assert!(matches!(
        conductor.run(ticket).unwrap().outcome,
        Outcome::Wait {
            on: Wait::Rerun,
            ..
        }
    ));
    let mut again = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Passed, 2);
    again.checks[0].name = JOB.to_string();
    world.code_host.set_pr(PrNumber(1), again).unwrap();
    put_run_at(
        &world.code_host,
        "c1",
        RunAttempt { run: 1, attempt: 2 },
        "pull_request",
        &[],
        &[],
    );
    conductor.run(ticket).unwrap();
    let seen = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "flake.seen")
        .map(|event| event.payload["test"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();
    assert!(
        !seen.iter().any(|name| name.contains("widget::build")),
        "{seen:?}"
    );
    assert!(
        seen.iter().any(|name| name.contains("widget::ordinary")),
        "{seen:?}"
    );
}

#[test]
fn verdict_build_failure_is_recorded_without_reopening_or_grouping() {
    let world = World::new();
    main_at(&world, "main", 9, &[]);
    let flake = world
        .store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: REPO.to_string(),
            title: "Flaky test: widget::build".into(),
            body: String::new(),
            kind: TicketKind::Bug,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    world
        .store
        .append_event(
            flake,
            "merge.done",
            &serde_json::json!({"pr": 42, "commit": "fix-commit"}),
        )
        .unwrap();
    world.store.close_ticket(flake).unwrap();
    let ticket = pr_failing(&world, &["widget::build"]);
    let mut passed_check = FakeCodeHost::snapshot(&sha("c1"), CheckState::Passed);
    passed_check.checks[0].name = JOB.to_string();
    world.code_host.set_pr(PrNumber(1), passed_check).unwrap();
    put_build_failure(
        &world.code_host,
        RunAttempt { run: 1, attempt: 1 },
        "widget::build",
        false,
    );
    let conductor = verdict_conductor(&world);
    conductor.run(ticket).unwrap();
    assert!(
        world
            .store
            .events(ticket)
            .unwrap()
            .iter()
            .any(|event| { event.name == "verdict.posted" && event.payload["state"] == "failure" })
    );
    assert!(
        !world
            .store
            .events(flake)
            .unwrap()
            .iter()
            .any(|event| event.name == "flake.sighted")
    );
    let mut again = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 2);
    again.checks[0].name = JOB.to_string();
    world.code_host.set_pr(PrNumber(1), again).unwrap();
    let at = RunAttempt { run: 1, attempt: 2 };
    put_run_at(
        &world.code_host,
        "c1",
        at,
        "pull_request",
        &["widget::build"],
        &[],
    );
    put_build_failure(&world.code_host, at, "widget::build", false);
    conductor.run(ticket).unwrap();
    let events = world.store.events(ticket).unwrap();
    let failure = events
        .iter()
        .find(|event| event.name == "wait_ci.failed")
        .unwrap();
    let excluded = failure.payload["build_failed"].as_array().unwrap();
    assert!(
        excluded
            .iter()
            .any(|name| name.as_str().unwrap().contains("widget::build"))
    );
    assert_eq!(
        world.store.ticket(flake).unwrap().state,
        TicketState::Closed
    );
    assert!(
        !world
            .store
            .events(flake)
            .unwrap()
            .iter()
            .any(|event| event.name == "flake.sighted")
    );
    let other = world.ticket(TicketKind::Task, &[]);
    world
        .store
        .append_event(other, "wait_ci.failed", &failure.payload)
        .unwrap();
    assert!(
        world
            .store
            .group_failures(REPO, 24 * 60 * 60 * 1000)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn stale_pending_checks_record_the_verdict_test_and_stop_a_repeat() {
    let world = World::new();
    main_at(&world, "main", 9, &[]);
    let ticket = pr_failing(&world, &["widget::holds_four"]);
    let mut pending = FakeCodeHost::snapshot(&sha("c1"), CheckState::Pending);
    pending.checks[0].name = JOB.to_string();
    world.code_host.set_pr(PrNumber(1), pending).unwrap();
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    let conductor = verdict_conductor(&world);
    conductor.run(ticket).unwrap();
    let merges: Vec<_> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "wait_ci.merged_main_before_rerun")
        .collect();
    assert_eq!(merges.len(), 1);
    assert_eq!(
        merges[0].payload["failed"],
        serde_json::json!(["widget::holds_four"])
    );

    let mut pending = FakeCodeHost::snapshot(&sha("m1"), CheckState::Pending);
    pending.checks[0].name = JOB.to_string();
    world.code_host.set_pr(PrNumber(1), pending).unwrap();
    put_run(&world, "m1", 2, "pull_request", &["widget::holds_four"]);
    world.git.set_merge_main(MergeMain::Merged(sha("m2")));
    conductor.run(ticket).unwrap();
    let record = world.record(ticket);
    assert_eq!(
        record
            .iter()
            .filter(|name| *name == "wait_ci.merged_main_before_rerun")
            .count(),
        1,
        "{record:?}"
    );
    assert!(record.contains(&"wait_ci.failed".to_string()), "{record:?}");
    assert!(!world.git.pushed().contains(&sha("m2")));
}

#[test]
fn a_head_failing_only_what_main_fails_now_passes_and_merges() {
    let world = World::new();
    main_at(&world, "m-red", 9, &["widget::flaky_clock"]);
    let ticket = pr_failing(&world, &["widget::flaky_clock"]);

    let conductor = verdict_conductor(&world);
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    assert_eq!(
        statuses(&world),
        [("c1".to_string(), "success".to_string())]
    );
    assert!(world.code_host.reruns().is_empty());
    assert!(jobs_of(&world, JobKind::Fix).is_empty());
    let record = world.record(ticket);
    assert!(record.contains(&"verdict.posted".to_string()), "{record:?}");
    assert!(record.contains(&"merge.done".to_string()), "{record:?}");
}

#[test]
fn a_head_failing_what_main_does_not_fail_gets_a_failure_and_no_merge() {
    let world = World::new();
    main_at(&world, "m-red", 9, &["widget::flaky_clock"]);
    let ticket = pr_failing(&world, &["widget::holds_four"]);

    let conductor = verdict_conductor(&world);
    let outcome = conductor.run(ticket).unwrap().outcome;
    assert_ne!(outcome, Outcome::Done);
    assert_eq!(
        statuses(&world),
        [("c1".to_string(), "failure".to_string())]
    );
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));
}

#[test]
fn a_forgiven_head_is_judged_again_at_the_merge_and_a_main_gone_green_merges_main_in() {
    let world = World::new();
    main_at(&world, "m-red", 9, &["widget::flaky_clock"]);
    let ticket = pr_failing(&world, &["widget::flaky_clock"]);
    // main's fix merges after the verdict forgave the failure and before
    // this PR merges: the failure is the PR's now.
    put_run(&world, "m-green", 10, "push", &[]);
    world
        .code_host
        .set_history_after_next_read(vec![(sha("m-green"), CommitCi::Green)]);
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    // CI on the head with main merged in passes.
    put_run(&world, "m1", 2, "pull_request", &[]);

    let conductor = verdict_conductor(&world);
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    assert_eq!(
        statuses(&world),
        [
            ("c1".to_string(), "success".to_string()),
            ("c1".to_string(), "failure".to_string()),
            ("m1".to_string(), "success".to_string()),
        ]
    );
    let record = world.record(ticket);
    assert!(
        record.contains(&"wait_ci.merged_main_before_rerun".to_string()),
        "{record:?}"
    );
    assert_eq!(world.git.pushed(), [sha("c1"), sha("m1")]);
    assert!(world.code_host.reruns().is_empty());
}

#[test]
fn a_same_commit_rerun_of_main_turning_green_is_not_forgiven_at_the_merge() {
    let world = World::new();
    main_at(&world, "m-red", 9, &["widget::flaky_clock"]);
    let ticket = pr_failing(&world, &["widget::flaky_clock"]);
    // After the verdict read main, run 9 is rerun on the same commit.
    // Once the one-minute cache expires, the merge-time read sees its new attempt.
    let clock = world.clock.clone();
    world.code_host.after_history_read(2, move |github| {
        clock.advance(std::time::Duration::from_secs(60));
        put_run_at(
            github,
            "m-red",
            RunAttempt { run: 9, attempt: 2 },
            "push",
            &[],
            &[],
        );
    });
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    put_run(&world, "m1", 2, "pull_request", &[]);

    let conductor = verdict_conductor(&world);
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    assert_eq!(
        statuses(&world),
        [
            ("c1".to_string(), "success".to_string()),
            ("c1".to_string(), "failure".to_string()),
            ("m1".to_string(), "success".to_string()),
        ]
    );
    let record = world.record(ticket);
    assert!(
        record.contains(&"wait_ci.merged_main_before_rerun".to_string()),
        "{record:?}"
    );
}

fn flaky_head(world: &World) -> TicketId {
    main_at(world, "m-green", 9, &[]);
    let ticket = pr_failing(world, &[]);
    put_run_at(
        &world.code_host,
        "c1",
        RunAttempt { run: 1, attempt: 1 },
        "pull_request",
        &[],
        &["widget::flaky_clock"],
    );
    let mut snapshot = FakeCodeHost::snapshot(&sha("c1"), CheckState::Passed);
    snapshot.checks[0].name = JOB.to_string();
    world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
    ticket
}

fn sightings(world: &World, ticket: TicketId) -> Vec<String> {
    let events = world.store.events(ticket).unwrap();
    events
        .into_iter()
        .filter(|e| e.name == "flake.seen")
        .map(|e| e.payload["commit"].to_string())
        .collect()
}

#[test]
fn a_nextest_retry_flake_is_sighted_once_under_either_policy() {
    for policy in [FlakePolicy::PassOnRerun, FlakePolicy::Fail] {
        let world = World::new();
        let ticket = flaky_head(&world);
        let mut conductor = verdict_conductor(&world);
        conductor.repo_mut().flake = policy;
        conductor.run(ticket).unwrap();
        // The same head read again records nothing new.
        conductor.run(ticket).unwrap();
        assert_eq!(sightings(&world, ticket), ["\"c1\""], "{policy:?}");
    }
}

#[test]
fn a_forgiven_failure_is_listed_in_full_in_the_pr_body() {
    let world = World::new();
    main_at(&world, "m-red", 9, &["widget::flaky_clock"]);
    let ticket = pr_failing(&world, &["widget::flaky_clock"]);
    let conductor = verdict_conductor(&world);
    assert_eq!(drive_with(&world, &conductor, ticket), Outcome::Done);
    let body = world.code_host.body(PrNumber(1)).unwrap();
    assert!(body.contains("## Known failing on main"), "{body}");
    assert!(
        body.contains("yard/test (linux): yard::end_to_end widget::flaky_clock"),
        "{body}"
    );
}

#[test]
fn a_build_only_failure_records_what_main_was_and_the_runner_seconds() {
    let world = World::new();
    main_at(&world, "m-red", 9, &["widget::flaky_clock"]);
    let ticket = pr_failing(&world, &[]);
    // A non-test job failed on the head: the verdict fails, and main's
    // state is recorded for measure 1.
    world.code_host.set_run_jobs(
        RunAttempt { run: 1, attempt: 1 },
        &[(JOB, "success"), ("clippy", "failure")],
    );
    world
        .code_host
        .set_run_job_seconds(RunAttempt { run: 1, attempt: 1 }, 600);
    let conductor = verdict_conductor(&world);
    conductor.run(ticket).unwrap();
    let events = world.store.events(ticket).unwrap();
    let posted = events
        .iter()
        .find(|e| e.name == "verdict.posted")
        .expect("a verdict was posted");
    assert_eq!(posted.payload["state"], "failure");
    assert_eq!(posted.payload["main_commit"], "m-red");
    assert_eq!(posted.payload["main_failing"].as_array().unwrap().len(), 1);
    assert_eq!(posted.payload["runner_seconds"][0][2], 1200);
}

#[test]
fn a_main_red_only_on_a_build_job_is_recorded_red_with_no_failing_tests() {
    let world = World::new();
    // main's decided head: every test passed, its build job failed.
    main_at(&world, "m-red", 9, &[]);
    world.code_host.put_commit_run(
        "m-red",
        CommitRun {
            workflow: "yard".to_string(),
            run: RunAttempt { run: 9, attempt: 1 },
            event: "push".to_string(),
            status: "completed".to_string(),
            conclusion: Some("failure".to_string()),
        },
    );
    world.code_host.set_run_jobs(
        RunAttempt { run: 9, attempt: 1 },
        &[(JOB, "success"), ("build", "failure")],
    );
    let ticket = pr_failing(&world, &[]);
    world.code_host.set_run_jobs(
        RunAttempt { run: 1, attempt: 1 },
        &[(JOB, "success"), ("clippy", "failure")],
    );
    verdict_conductor(&world).run(ticket).unwrap();
    let events = world.store.events(ticket).unwrap();
    let posted = events
        .iter()
        .find(|e| e.name == "verdict.posted")
        .expect("a verdict was posted");
    assert_eq!(posted.payload["state"], "failure");
    assert_eq!(posted.payload["main_commit"], "m-red");
    assert_eq!(posted.payload["main_failing"].as_array().unwrap().len(), 0);
    assert_eq!(posted.payload["main_red"], true);
}

#[test]
fn an_attempt_that_uploaded_no_report_is_not_judged_by_an_earlier_attempts() {
    let world = World::new();
    main_at(&world, "m-red", 9, &["widget::flaky_clock"]);
    // Attempt 1 failed only what main fails and uploaded its report; the
    // rerun, attempt 2, failed its test job and uploaded none.
    let ticket = pr_failing(&world, &["widget::flaky_clock"]);
    let second = RunAttempt { run: 1, attempt: 2 };
    world.code_host.put_commit_run(
        "c1",
        CommitRun {
            workflow: "yard".to_string(),
            run: second,
            event: "pull_request".to_string(),
            status: "completed".to_string(),
            conclusion: Some("failure".to_string()),
        },
    );
    world.code_host.set_run_jobs(second, &[(JOB, "failure")]);
    verdict_conductor(&world).run(ticket).unwrap();
    let events = world.store.events(ticket).unwrap();
    let posted = events
        .iter()
        .find(|e| e.name == "verdict.posted")
        .expect("a verdict was posted");
    assert_eq!(posted.payload["state"], "failure");
    assert!(posted.payload["forgiven"].as_array().unwrap().is_empty());
}

#[test]
fn forgiven_failure_after_rerun_is_not_sighted_as_a_flake() {
    let world = World::new();
    main_at(&world, "m-red", 9, &["widget::flaky_clock"]);
    world.code_host.set_main_red("m-red", &[JOB]);
    let ticket = pr_failing(&world, &["widget::flaky_clock", "widget::holds_four"]);
    world
        .code_host
        .set_failed_tests(&sha("c1"), &["widget::flaky_clock", "widget::holds_four"]);
    let conductor = verdict_conductor(&world);
    assert_eq!(
        conductor.run(ticket).unwrap().outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            on: Wait::Rerun,
        }
    );
    let mut again = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 2);
    again.checks[0].name = JOB.to_string();
    world.code_host.set_pr(PrNumber(1), again).unwrap();
    put_run_at(
        &world.code_host,
        "c1",
        RunAttempt { run: 1, attempt: 2 },
        "pull_request",
        &["widget::flaky_clock"],
        &[],
    );

    conductor.run(ticket).unwrap();
    let seen: Vec<_> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "flake.seen")
        .map(|event| event.payload["test"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(seen, ["widget::holds_four"]);
}

#[test]
fn rerun_sights_only_the_one_of_seven_that_passed() {
    let failed = [
        "widget::one",
        "widget::two",
        "widget::three",
        "widget::four",
        "widget::five",
        "widget::six",
    ];
    let original = [
        "widget::one",
        "widget::two",
        "widget::three",
        "widget::four",
        "widget::five",
        "widget::six",
        "widget::seven",
    ];
    for policy in [FlakePolicy::PassOnRerun, FlakePolicy::Fail] {
        let world = World::new();
        main_at(&world, "m-red", 9, &failed);
        world.code_host.set_main_red("m-red", &[JOB]);
        let ticket = pr_failing(&world, &original);
        let closed_flake = world
            .store
            .new_ticket(&NewTicket {
                github_issue: None,
                repo: REPO.to_string(),
                title: "Flaky test: widget::one".to_string(),
                body: String::new(),
                kind: TicketKind::Bug,
                internal: false,
                blocked_by: Vec::new(),
                tier: Tier::Normal,
            })
            .unwrap()
            .id;
        world.store.close_ticket(closed_flake).unwrap();
        world.code_host.set_failed_tests(&sha("c1"), &original);
        let mut conductor = verdict_conductor(&world);
        conductor.repo_mut().flake = policy;
        assert!(matches!(
            conductor.run(ticket).unwrap().outcome,
            Outcome::Wait {
                on: Wait::Rerun,
                ..
            }
        ));
        let mut again = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 2);
        again.checks[0].name = JOB.to_string();
        world.code_host.set_pr(PrNumber(1), again).unwrap();
        put_run_at(
            &world.code_host,
            "c1",
            RunAttempt { run: 1, attempt: 2 },
            "pull_request",
            &failed,
            &[],
        );
        let outcome = conductor.run(ticket).unwrap().outcome;
        if policy == FlakePolicy::Fail {
            assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");
        } else {
            assert_eq!(outcome, Outcome::Done);
        }
        let events = world.store.events(ticket).unwrap();
        let seen: Vec<_> = events
            .iter()
            .filter(|event| event.name == "flake.seen")
            .map(|event| event.payload["test"].as_str().unwrap())
            .collect();
        assert_eq!(seen, ["widget::seven"], "{policy:?}");
        assert_eq!(
            world.store.ticket(closed_flake).unwrap().state,
            TicketState::Closed
        );
        assert!(!events.iter().any(|event| event.name == "flake.filed"));
    }
}

#[test]
fn rerun_with_every_failure_forgiven_passes_without_flakes() {
    for policy in [FlakePolicy::PassOnRerun, FlakePolicy::Fail] {
        let world = World::new();
        main_at(&world, "m-green", 9, &[]);
        let ticket = pr_failing(&world, &["widget::one", "widget::two"]);
        world
            .code_host
            .set_failed_tests(&sha("c1"), &["widget::one", "widget::two"]);
        let mut conductor = verdict_conductor(&world);
        conductor.repo_mut().flake = policy;
        assert!(matches!(
            conductor.run(ticket).unwrap().outcome,
            Outcome::Wait {
                on: Wait::Rerun,
                ..
            }
        ));
        main_at(&world, "m-red", 10, &["widget::one", "widget::two"]);
        let mut again = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 2);
        again.checks[0].name = JOB.to_string();
        world.code_host.set_pr(PrNumber(1), again).unwrap();
        put_run_at(
            &world.code_host,
            "c1",
            RunAttempt { run: 1, attempt: 2 },
            "pull_request",
            &["widget::one", "widget::two"],
            &[],
        );
        assert_eq!(
            conductor.run(ticket).unwrap().outcome,
            Outcome::Done,
            "{policy:?}"
        );
        let events = world.store.events(ticket).unwrap();
        assert!(
            !events
                .iter()
                .any(|event| event.name == "flake.seen" || event.name == "flake.filed")
        );
        assert!(
            !world
                .store
                .list_tickets()
                .unwrap()
                .iter()
                .any(|ticket| ticket.title.starts_with("Flaky test"))
        );
    }
}

// ci-throughput.md, section 3: with a verdict, fix_ci gets the unforgiven
// tests by full identity, even when main fails the same job.
#[test]
fn a_new_test_in_a_job_main_fails_too_starts_fix_ci_with_that_test_only() {
    let world = World::new();
    main_at(&world, "m-red", 9, &["widget::flaky_clock"]);
    world.code_host.set_main_red("m-red", &[JOB]);
    let ticket = pr_failing(&world, &["widget::flaky_clock", "widget::holds_four"]);
    world
        .code_host
        .add_failed_log(&sha("c1"), JOB, "widget::holds_four FAILED");
    let conductor = verdict_conductor(&world);
    let rerun = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    };
    assert_eq!(conductor.run(ticket).unwrap().outcome, rerun);
    let mut again = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 2);
    again.checks[0].name = JOB.to_string();
    world.code_host.set_pr(PrNumber(1), again).unwrap();
    let second = RunAttempt { run: 1, attempt: 2 };
    put_run_at(
        &world.code_host,
        "c1",
        second,
        "pull_request",
        &["widget::flaky_clock", "widget::holds_four"],
        &[],
    );

    let report = format!(
        r#"<testsuites><testsuite name="{BINARY}"><testcase name="widget::holds_three"/><testcase name="widget::flaky_clock"><failure>main's failure</failure></testcase><testcase name="widget::holds_four"><failure message="assertion failed">thread panicked</failure><system-err><![CDATA[first differing drawing line: expected blue, got red]]></system-err></testcase></testsuite></testsuites>"#
    );
    let binaries = format!(
        r#"{{"rust-build-meta": {{}}, "rust-binaries": {{"{BINARY}": {{"binary-id": "{BINARY}", "binary-name": "end_to_end", "kind": "test", "build-platform": "target"}}}}}}"#
    );
    world.code_host.put_artifact(
        second,
        ARTIFACT,
        &[("junit.xml", &report), ("binaries.json", &binaries)],
    );

    conductor.run(ticket).unwrap();

    let record = world.record(ticket);
    assert!(!record.contains(&"parked".to_string()), "{record:?}");
    let events = world.store.events(ticket).unwrap();
    let failed = events.iter().find(|e| e.name == "wait_ci.failed").unwrap();
    assert_eq!(failed.payload["checks"], serde_json::json!([JOB]));
    let new = failed.payload["new"].as_array().unwrap();
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(new[0].as_str().unwrap().ends_with("widget::holds_four"));
    let fixes = jobs_of(&world, JobKind::Fix);
    assert_eq!(fixes.len(), 1);
    let brief = &fixes[0].brief;
    assert!(brief.contains("holds_four"), "{brief}");
    assert!(brief.contains("fails on main too"), "{brief}");
    assert!(brief.contains("assertion failed"), "{brief}");
    assert!(brief.contains("thread panicked"), "{brief}");
    assert!(
        brief.contains("first differing drawing line: expected blue, got red"),
        "{brief}"
    );
    assert!(!brief.contains("main's failure"), "{brief}");
}

/// `wait_ci.failed` lists in `jobs` the entries of `new` that name a job, so
/// a test named like one is not among them (t-1720).
#[test]
fn a_ci_failure_lists_which_new_entries_are_jobs() {
    const TEST: &str = "widget::request ended failure";
    let world = World::new();
    main_at(&world, "main", 9, &[]);
    let ticket = pr_failing(&world, &[TEST]);
    let conductor = verdict_conductor(&world);
    let jobs = [(JOB, "failure"), ("mutants", "failure")];
    world
        .code_host
        .set_run_jobs(RunAttempt { run: 1, attempt: 1 }, &jobs);
    conductor.run(ticket).unwrap();
    let mut again = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 2);
    again.checks[0].name = JOB.to_string();
    world.code_host.set_pr(PrNumber(1), again).unwrap();
    let second = RunAttempt { run: 1, attempt: 2 };
    put_run_at(&world.code_host, "c1", second, "pull_request", &[TEST], &[]);
    world.code_host.set_run_jobs(second, &jobs);

    conductor.run(ticket).unwrap();

    let events = world.store.events(ticket).unwrap();
    let failed = events.iter().find(|e| e.name == "wait_ci.failed").unwrap();
    assert_eq!(
        failed.payload["jobs"],
        serde_json::json!(["yard/mutants ended failure"])
    );
    let new = failed.payload["new"].as_array().unwrap();
    assert_eq!(new.len(), 2, "{new:?}");
}

/// A closed fix ticket stays closed when a branch that holds the fix breaks
/// its test on the run and the rerun while main passes it (t-1520, D-1520-1).
/// A flake ticket of `widget::holds_four`, closed with its fix merged as
/// `fix-commit`.
fn closed_fix(world: &World) -> TicketId {
    let fixed = world
        .store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: REPO.to_string(),
            title: "Flaky test: widget::holds_four".to_string(),
            body: String::new(),
            kind: TicketKind::Bug,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    let merged = serde_json::json!({"pr": 42, "commit": "fix-commit"});
    world
        .store
        .append_event(fixed, "merge.done", &merged)
        .unwrap();
    world.store.close_ticket(fixed).unwrap();
    fixed
}

/// The sightings on `fixed` that reopened nothing.
fn excepted(world: &World, fixed: TicketId) -> Vec<serde_json::Value> {
    world
        .store
        .events(fixed)
        .unwrap()
        .into_iter()
        .filter(|event| event.payload["excepted"] == true)
        .map(|event| event.payload)
        .collect()
}

#[test]
fn a_branchs_own_repeated_failure_does_not_reopen_the_closed_fix_ticket() {
    let world = World::new();
    main_at(&world, "m-green", 9, &[]);
    let fixed = closed_fix(&world);
    let ticket = pr_failing(&world, &["widget::holds_four"]);
    // After the build, which makes c1: the branch holds the fix.
    world.git.add_commit("c1", "fix-commit");
    let conductor = verdict_conductor(&world);
    let rerun = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Rerun,
    };
    assert_eq!(conductor.run(ticket).unwrap().outcome, rerun);
    let mut again = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 2);
    again.checks[0].name = JOB.to_string();
    world.code_host.set_pr(PrNumber(1), again).unwrap();
    put_run_at(
        &world.code_host,
        "c1",
        RunAttempt { run: 1, attempt: 2 },
        "pull_request",
        &["widget::holds_four"],
        &[],
    );

    conductor.run(ticket).unwrap();

    assert!(world.record(ticket).contains(&"wait_ci.failed".to_string()));
    assert_eq!(
        world.store.ticket(fixed).unwrap().state,
        TicketState::Closed
    );
    let sighted = excepted(&world, fixed);
    let expected = serde_json::json!({
        "test": "widget::holds_four", "on": ticket, "commit": "c1", "excepted": true
    });
    assert_eq!(sighted, [expected]);
}

#[test]
fn a_reclosed_fix_keeps_its_merged_fix_for_a_branchs_repeated_failure() {
    let world = World::new();
    main_at(&world, "m-green", 9, &[]);
    let fixed = closed_fix(&world);
    world
        .store
        .reopen_sighted(fixed, "widget::holds_four", fixed)
        .unwrap();
    world
        .store
        .append_event(
            fixed,
            "close.requested",
            &serde_json::json!({"reason": "fixed"}),
        )
        .unwrap();
    world.store.close_ticket(fixed).unwrap();
    let ticket = pr_failing(&world, &["widget::holds_four"]);
    world.git.add_commit("c1", "fix-commit");
    world.git.add_commit("m1", "fix-commit");
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    let conductor = verdict_conductor(&world);
    conductor.run(ticket).unwrap();
    let mut merged = FakeCodeHost::snapshot(&sha("m1"), CheckState::Failed);
    merged.checks[0].name = JOB.to_string();
    world.code_host.set_pr(PrNumber(1), merged).unwrap();
    put_run(&world, "m1", 2, "pull_request", &["widget::holds_four"]);
    conductor.run(ticket).unwrap();
    assert!(world.record(ticket).contains(&"wait_ci.failed".to_string()));
    assert_eq!(
        world.store.ticket(fixed).unwrap().state,
        TicketState::Closed
    );
    assert_eq!(
        excepted(&world, fixed),
        [
            serde_json::json!({"test": "widget::holds_four", "on": ticket, "commit": "m1", "excepted": true})
        ]
    );
}

#[test]
fn a_failure_again_on_the_merge_head_is_only_noted() {
    let world = World::new();
    main_at(&world, "m-green", 9, &[]);
    let fixed = closed_fix(&world);
    let ticket = pr_failing(&world, &["widget::holds_four"]);
    world.git.add_commit("c1", "fix-commit");
    world.git.add_commit("m1", "fix-commit");
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    let conductor = verdict_conductor(&world);
    conductor.run(ticket).unwrap();
    let mut merged = FakeCodeHost::snapshot(&sha("m1"), CheckState::Failed);
    merged.checks[0].name = JOB.to_string();
    world.code_host.set_pr(PrNumber(1), merged).unwrap();
    put_run(&world, "m1", 2, "pull_request", &["widget::holds_four"]);

    conductor.run(ticket).unwrap();

    assert!(world.record(ticket).contains(&"wait_ci.failed".to_string()));
    assert_eq!(excepted(&world, fixed).len(), 1);
    assert_eq!(
        world.store.ticket(fixed).unwrap().state,
        TicketState::Closed
    );
}

#[test]
fn a_single_failure_with_no_rerun_reopens_the_closed_fix_ticket() {
    let world = World::new();
    main_at(&world, "m-green", 9, &[]);
    let fixed = closed_fix(&world);
    let ticket = pr_failing(&world, &["widget::holds_four"]);
    world.git.add_commit("c1", "fix-commit");
    let mut conductor = verdict_conductor(&world);
    conductor.repo_mut().rerun_failed_checks = false;

    conductor.run(ticket).unwrap();

    assert!(world.record(ticket).contains(&"wait_ci.failed".to_string()));
    assert!(excepted(&world, fixed).is_empty());
    assert_eq!(world.store.ticket(fixed).unwrap().state, TicketState::Open);
}

#[test]
fn a_repeated_failure_reopens_when_mains_result_is_not_known() {
    let world = World::new();
    main_at(&world, "m-green", 9, &[]);
    // main is green, but its run has no job of that test.
    let main_run = RunAttempt { run: 9, attempt: 1 };
    world
        .code_host
        .set_run_jobs(main_run, &[("lint", "success")]);
    let fixed = closed_fix(&world);
    let ticket = pr_failing(&world, &["widget::holds_four"]);
    world.git.add_commit("c1", "fix-commit");
    let conductor = verdict_conductor(&world);
    conductor.run(ticket).unwrap();
    let mut again = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 2);
    again.checks[0].name = JOB.to_string();
    world.code_host.set_pr(PrNumber(1), again).unwrap();
    put_run_at(
        &world.code_host,
        "c1",
        RunAttempt { run: 1, attempt: 2 },
        "pull_request",
        &["widget::holds_four"],
        &[],
    );

    conductor.run(ticket).unwrap();

    assert!(world.record(ticket).contains(&"wait_ci.failed".to_string()));
    assert!(excepted(&world, fixed).is_empty());
    assert_eq!(world.store.ticket(fixed).unwrap().state, TicketState::Open);
}

/// A second workflow's run on `c1`, at `attempt`, with no test job.
fn put_app_run(world: &World, attempt: u32, conclusion: &str) {
    let at = RunAttempt { run: 2, attempt };
    world.code_host.put_commit_run(
        "c1",
        CommitRun {
            workflow: "app".to_string(),
            run: at,
            event: "pull_request".to_string(),
            status: "completed".to_string(),
            conclusion: Some(conclusion.to_string()),
        },
    );
    world.code_host.set_run_jobs(at, &[("lint", conclusion)]);
}

// The test failed once, in run 1: only the other workflow's run is new.
#[test]
fn another_workflows_new_attempt_is_no_rerun_of_the_test_and_reopens() {
    let world = World::new();
    main_at(&world, "m-green", 9, &[]);
    let fixed = closed_fix(&world);
    let ticket = pr_failing(&world, &["widget::holds_four"]);
    world.git.add_commit("c1", "fix-commit");
    put_app_run(&world, 1, "failure");
    let conductor = verdict_conductor(&world);
    conductor.run(ticket).unwrap();
    let mut again = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 2);
    again.checks[0].name = JOB.to_string();
    world.code_host.set_pr(PrNumber(1), again).unwrap();
    put_app_run(&world, 2, "success");

    conductor.run(ticket).unwrap();

    assert!(world.record(ticket).contains(&"wait_ci.failed".to_string()));
    let events = world.store.events(ticket).unwrap();
    let verdicts: Vec<_> = events
        .iter()
        .filter(|event| event.name == "verdict.posted")
        .map(|event| event.payload["runs"].clone())
        .collect();
    assert_eq!(
        verdicts,
        [
            serde_json::json!([[1, 1], [2, 1]]),
            serde_json::json!([[1, 1], [2, 2]])
        ]
    );
    assert!(excepted(&world, fixed).is_empty());
    assert_eq!(world.store.ticket(fixed).unwrap().state, TicketState::Open);
}

// main's job succeeded, but its report does not name the test: whether main
// passes it is not known.
#[test]
fn a_repeated_failure_reopens_when_mains_passing_job_did_not_run_the_test() {
    let world = World::new();
    main_at(&world, "m-green", 9, &[]);
    let junit = format!(
        "<testsuites name=\"nextest-run\"><testsuite name=\"{BINARY}\"><testcase name=\"widget::holds_three\"/></testsuite></testsuites>"
    );
    let binaries = format!(r#"{{"rust-binaries": {{"{BINARY}": {{"binary-id": "{BINARY}"}}}}}}"#);
    world.code_host.put_artifact(
        RunAttempt { run: 9, attempt: 1 },
        ARTIFACT,
        &[
            ("junit.xml", junit.as_str()),
            ("binaries.json", binaries.as_str()),
        ],
    );
    let fixed = closed_fix(&world);
    let ticket = pr_failing(&world, &["widget::holds_four"]);
    world.git.add_commit("c1", "fix-commit");
    let conductor = verdict_conductor(&world);
    conductor.run(ticket).unwrap();
    let mut again = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Failed, 2);
    again.checks[0].name = JOB.to_string();
    world.code_host.set_pr(PrNumber(1), again).unwrap();
    put_run_at(
        &world.code_host,
        "c1",
        RunAttempt { run: 1, attempt: 2 },
        "pull_request",
        &["widget::holds_four"],
        &[],
    );

    conductor.run(ticket).unwrap();

    assert!(world.record(ticket).contains(&"wait_ci.failed".to_string()));
    assert!(excepted(&world, fixed).is_empty());
    assert_eq!(world.store.ticket(fixed).unwrap().state, TicketState::Open);
}
