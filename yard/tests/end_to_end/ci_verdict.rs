use super::*;

use yard::config::{CiVerdict, CiVerdictGate, TestJob};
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
        }],
    }
}

fn verdict_conductor(world: &World) -> Conductor<'_> {
    let mut conductor = world.conductor("lane-a");
    conductor.config.ci_verdict = Some(gate());
    conductor
}

/// Run `run` on `commit`, completed as `conclusion`, its test job's artifact
/// failing the tests in `failed` and passing `widget::holds_three`.
fn put_run(world: &World, commit: &str, run: i64, event: &str, failed: &[&str]) {
    let conclusion = if failed.is_empty() {
        "success"
    } else {
        "failure"
    };
    world.github.put_commit_run(
        commit,
        CommitRun {
            workflow: "yard".to_string(),
            run: RunAttempt { run, attempt: 1 },
            event: event.to_string(),
            status: "completed".to_string(),
            conclusion: Some(conclusion.to_string()),
        },
    );
    world
        .github
        .set_run_jobs(RunAttempt { run, attempt: 1 }, &[(JOB, conclusion)]);
    let mut cases = String::from(
        "    <testcase name=\"widget::holds_three\" classname=\"yard::end_to_end\"></testcase>\n",
    );
    for test in failed {
        cases.push_str(&format!(
            "    <testcase name=\"{test}\" classname=\"{BINARY}\"><failure type=\"test failure\">panicked</failure></testcase>\n"
        ));
    }
    let junit = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites name=\"nextest-run\">\n  <testsuite name=\"{BINARY}\">\n{cases}  </testsuite>\n</testsuites>\n"
    );
    let binaries = format!(
        r#"{{"rust-build-meta": {{}}, "rust-binaries": {{"{BINARY}": {{"binary-id": "{BINARY}", "binary-name": "end_to_end", "kind": "test", "build-platform": "target"}}}}}}"#
    );
    world.github.put_artifact(
        run,
        ARTIFACT,
        &[
            ("junit.xml", junit.as_str()),
            ("binaries.json", binaries.as_str()),
        ],
    );
}

/// main at `head`, decided, failing `failed`.
fn main_at(world: &World, head: &str, run: i64, failed: &[&str]) {
    let ci = if failed.is_empty() {
        CommitCi::Green
    } else {
        CommitCi::Ended("failure".to_string())
    };
    world.github.set_history(vec![(sha(head), ci)]);
    put_run(world, head, run, "push", failed);
}

/// The PR at `c1` with its test job failed on run 1, failing `failed`.
fn pr_failing(world: &World, failed: &[&str]) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.github.open_with(CheckState::Pending);
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            on: Wait::ChecksPending,
            ..
        }
    ));
    let mut snapshot = FakeGitHub::snapshot(&sha("c1"), CheckState::Failed);
    snapshot.checks[0].name = JOB.to_string();
    world.github.set_pr(PrNumber(1), snapshot).unwrap();
    put_run(world, "c1", 1, "pull_request", failed);
    ticket
}

fn statuses(world: &World) -> Vec<(String, String)> {
    world
        .github
        .ci_statuses()
        .into_iter()
        .map(|(head, state, _)| (head.0, state))
        .collect()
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
    assert!(world.github.reruns().is_empty());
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
        .github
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
    assert!(world.github.reruns().is_empty());
}
