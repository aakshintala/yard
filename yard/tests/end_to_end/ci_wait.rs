use super::*;

#[test]
fn a_pass_on_another_host_than_the_one_a_ticket_is_placed_on_touches_no_disk() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    // An earlier pass, on another host, died before `claim.done`.
    let payload = serde_json::json!({"host": "other-host"});
    world
        .store
        .append_event(ticket, "placed", &payload)
        .unwrap();

    let error = world.conductor("lane-a").run(ticket).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("placed on other-host, not test-host"),
        "{error}"
    );
    let names: Vec<String> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .map(|event| event.name)
        .collect();
    assert_eq!(names, ["placed"]);
    assert_eq!(world.git.worktree_calls(), 0);
}

#[test]
fn a_ticket_runs_from_claim_to_after_merge_with_each_step_in_the_record_once() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let dependant = world.ticket(TicketKind::Task, &[ticket]);

    assert_eq!(world.run(ticket), done());
    // The host goes in the record before the worktree is made.
    let events = world.store.events(ticket).unwrap();
    assert_eq!(events[0].name, "placed");
    assert_eq!(events[1].name, "claim.done");

    let record = [
        "claim.done",
        "questions.done",
        "build.done",
        "check.done",
        "review.done",
        "review.done",
        "push.done",
        "open_pr.done",
        "wait_ci.done",
        "merge.done",
        "after_merge.worktree_removed",
        "after_merge.branch_deleted",
        "after_merge.done",
    ];
    assert_eq!(world.record(ticket), record);
    assert_eq!(
        world.job_kinds(),
        [
            JobKind::Questions,
            JobKind::Build,
            JobKind::Check,
            JobKind::Review,
            JobKind::Behaviour
        ]
    );

    // The PR was opened for the pushed commit and merged with the review
    // status on that exact commit.
    assert_eq!(world.git.pushed(), [sha("c1")]);
    assert_eq!(world.code_host.opened()[0].head, sha("c1"));
    assert_eq!(
        world.code_host.statuses(),
        [(sha("c1"), ReviewStatus::Approved)]
    );
    let pr = world.code_host.fetch_pr(REPO, PrNumber(1)).unwrap();
    assert_eq!(pr.state, PrState::Merged);

    // After merge: the ticket is closed, its claim is gone and the ticket it
    // blocked is ready.
    assert_eq!(
        world.store.ticket(ticket).unwrap().state,
        TicketState::Closed
    );
    let last = world.store.events(ticket).unwrap().pop().unwrap();
    assert_eq!(last.payload, serde_json::json!({"unblocked": ["t-2"]}));
    let ready = world.store.ready_list().unwrap();
    assert_eq!(ready.iter().map(|t| t.id).collect::<Vec<_>>(), [dependant]);

    // The run and its jobs are in the store.
    let runs = world.store.runs(ticket).unwrap();
    assert_eq!(runs[0].outcome.as_deref(), Some("done"));
    let jobs = world.store.jobs(ticket).unwrap();
    assert!(
        jobs.iter()
            .all(|job| job.state == Some(JobState::Succeeded))
    );

    // A finished ticket stays finished: another pass does nothing.
    assert_eq!(world.run(ticket), done());
    assert_eq!(world.record(ticket), record);
    assert_eq!(world.jobs.started().len(), 5);
}

#[test]
fn a_review_finding_is_fixed_and_verified_before_the_merge() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let finding = "The widget drops its fourth item without an error.";
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(finding.to_string(), Cause::TestGap)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);

    // The reviews, the fix and its verify all run before the first push:
    // one pass takes the ticket to the merge, and CI runs once, on the
    // reviewed head.
    assert_eq!(world.run(ticket), done());

    assert_eq!(
        world.record(ticket),
        [
            "claim.done",
            "questions.done",
            "build.done",
            "check.done",
            "review.done",
            "review.done",
            "fix.done",
            "check.done",
            "verify.done",
            "push.done",
            "open_pr.done",
            "wait_ci.done",
            "merge.done",
            "after_merge.worktree_removed",
            "after_merge.branch_deleted",
            "after_merge.done",
        ]
    );

    // The fix and the verify were each given the finding, the verify with
    // the fix's claim beside it, and the verify closed it.
    let started = world.jobs.started();
    for kind in [JobKind::Fix, JobKind::Verify] {
        let spec = started.iter().find(|spec| spec.kind == kind).unwrap();
        assert_eq!(spec.findings.len(), 1, "{kind}");
        let body = &spec.findings[0].body;
        assert_eq!(body.lines().next(), Some(finding), "{kind}");
        assert_eq!(spec.findings[0].cause, Cause::TestGap, "{kind}");
    }
    assert_eq!(world.store.open_findings(ticket).unwrap(), Vec::new());
    // `review.done` gives each finding's cause in the order of its ids.
    let reviews: Vec<_> = world
        .store
        .events(ticket)
        .unwrap()
        .into_iter()
        .filter(|event| event.name == "review.done")
        .map(|event| event.payload["causes"].clone())
        .collect();
    assert_eq!(
        reviews,
        [serde_json::json!(["test_gap"]), serde_json::json!([])]
    );

    // The review status went on the fixed commit, the one that merged.
    assert_eq!(
        world.code_host.statuses(),
        [(sha("c2"), ReviewStatus::Approved)]
    );
    assert_eq!(world.git.pushed(), [sha("c2")]);
    assert_eq!(world.code_host.opened()[0].head, sha("c2"));
    let outcomes: Vec<_> = world.store.runs(ticket).unwrap();
    let outcomes: Vec<_> = outcomes.iter().map(|run| run.outcome.as_deref()).collect();
    assert_eq!(outcomes, [Some("done")]);
}

/// Each job is named the repo docs its step, the ticket's labels and, for a
/// fix, review or verify, the branch's diff call for (move.md section 9).
#[test]
fn each_job_is_named_the_repo_docs_its_step_labels_and_diff_call_for() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.store.label(ticket, "area:tui", false).unwrap();
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![("The widget drops an item.".to_string(), Cause::TestGap)],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    world
        .git
        .set_changed_paths(&["crates/app/tests/screens.rs"]);
    // A named file main does not have is left out.
    world.git.set_not_on_main(&["docs/gone.md"]);
    let mut conductor = world.conductor("lane-a");
    conductor.repo_mut().docs = toml::from_str(
        r#"
        always = ["AGENTS.md", "docs/gone.md"]
        by_step = { build = ["docs/code-quality.md"] }
        by_label = { "area:tui" = ["docs/tui.md"], "area:cli" = ["docs/cli.md"] }
        by_path = { "crates/*/tests/" = ["docs/testing.md"], "Cargo.toml" = ["docs/deps.md"] }
        rule = "When code and a doc disagree, the doc wins."
        "#,
    )
    .unwrap();
    conductor.run(ticket).unwrap();
    let caught_up = FakeCodeHost::snapshot(&sha("c2"), CheckState::Passed);
    world.code_host.set_pr(PrNumber(1), caught_up).unwrap();
    assert_eq!(conductor.run(ticket).unwrap(), done());

    let started = world.jobs.started();
    let docs = |kind: JobKind| {
        let spec = started.iter().find(|spec| spec.kind == kind).unwrap();
        spec.docs.clone()
    };
    let section = |files: &[&str]| {
        let list: String = files.iter().map(|file| format!("- `{file}`\n")).collect();
        format!(
            "## Repo docs\n\nRead these files of the repo before you start:\n\n{list}\n\
             When code and a doc disagree, the doc wins.\n"
        )
    };
    assert_eq!(
        docs(JobKind::Build),
        section(&["AGENTS.md", "docs/code-quality.md", "docs/tui.md"])
    );
    for kind in [JobKind::Review, JobKind::Fix, JobKind::Verify] {
        let named = section(&["AGENTS.md", "docs/tui.md", "docs/testing.md"]);
        assert_eq!(docs(kind), named, "{kind}");
    }
    // The check runs no model and reads no brief.
    assert_eq!(docs(JobKind::Check), "");
}

#[test]
fn a_pr_read_with_a_stale_head_or_no_checks_is_a_wait() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);

    // The record says c1 was pushed and a PR is open. GitHub still shows c0.
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    let pr = world.code_host.open_pr(&open_pr(&worktree, "c0")).unwrap();
    let job = JobId(1);
    // Made through the fake git, so its ancestry is known to the fake.
    let commit = world.git.commit(&worktree, "t-7: work").unwrap();
    assert_eq!(commit, sha("c1"));
    for event in [
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree,
        },
        Event::QuestionsAsked {
            job,
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Built {
            job,
            commit: commit.clone(),
            node: None,
        },
        Event::Checked {
            job,
            commit: commit.clone(),
            receipt: None,
        },
        Event::Pushed {
            commit: commit.clone(),
        },
        Event::PrOpened { pr },
    ] {
        let (name, payload) = event.to_row().unwrap();
        world.store.append_event(ticket, &name, &payload).unwrap();
    }
    let record = world.record(ticket);

    let stale = PrWait::StaleHead {
        seen: sha("c0"),
        pushed: commit.clone(),
    };
    let waits = |on| Outcome::Wait {
        step: Step::WaitCi,
        on,
    };
    assert_eq!(world.run(ticket).outcome, waits(Wait::Pr(stale)));

    // The right head with an empty check list is still a wait.
    let mut snapshot = FakeCodeHost::snapshot(&commit, CheckState::Passed);
    snapshot.checks.clear();
    world.code_host.set_pr(pr, snapshot).unwrap();
    assert_eq!(
        world.run(ticket).outcome,
        waits(Wait::Pr(PrWait::NoChecks {
            mergeable: Mergeable::Mergeable
        }))
    );

    // So is a check that has not finished.
    let pending = FakeCodeHost::snapshot(&commit, CheckState::Pending);
    world.code_host.set_pr(pr, pending).unwrap();
    let reads = world.code_host.pr_reads();
    assert_eq!(world.run(ticket).outcome, waits(Wait::ChecksPending));
    // The pass reads the PR once: what keeps the conditions reuses its read.
    assert_eq!(world.code_host.pr_reads(), reads + 1);

    // A wait appends nothing and starts no job, and the lane keeps its claim.
    assert_eq!(world.record(ticket), record);
    assert_eq!(world.jobs.started(), Vec::new());
    assert!(matches!(
        world.conductor("lane-b").run(ticket),
        Err(ConductorError::Store(StoreError::AlreadyClaimed { holder, .. })) if holder == "lane-a"
    ));

    // Once the pushed head shows green, the same ticket carries on to the end.
    let green = FakeCodeHost::snapshot(&commit, CheckState::Passed);
    world.code_host.set_pr(pr, green).unwrap();
    assert_eq!(world.run(ticket), done());
    assert_eq!(
        world.record(ticket)[record.len()..],
        [
            "wait_ci.done",
            "review.done",
            "review.done",
            "merge.done",
            "after_merge.worktree_removed",
            "after_merge.branch_deleted",
            "after_merge.done"
        ]
    );
}

/// A ticket whose PR is open at the pushed commit `c1`, with no checks on it
/// and a mergeable state GitHub has not worked out yet, as just after a push.
pub(super) fn no_checks_at_the_pushed_head(world: &World) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    no_checks_at(world, Mergeable::Unknown);
    ticket
}

/// Show the PR open at `c1` with no checks, in `mergeable` state.
fn no_checks_at(world: &World, mergeable: Mergeable) {
    let mut snapshot = FakeCodeHost::snapshot(&sha("c1"), CheckState::Pending);
    snapshot.checks.clear();
    snapshot.mergeable = mergeable;
    world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
}

/// The `ci_missing` park's `seen` when the repo has no workflow that filters
/// by path, 16 minutes after the push of `c1`, and GitHub has still not
/// worked out whether the PR conflicts.
const NO_RUN_IN_16: &str = "no workflow run was created for c1; no check started on c1 in 16 minutes; mergeable state: UNKNOWN";

fn no_checks_wait() -> Outcome {
    Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::Pr(PrWait::NoChecks {
            mergeable: Mergeable::Unknown,
        }),
    }
}

#[test]
fn no_ci_allows_an_empty_head_and_rechecks_the_policy_on_later_passes() {
    let world = World::new();
    let ticket = no_checks_at_the_pushed_head(&world);
    assert_eq!(world.run(ticket).outcome, no_checks_wait());
    assert_eq!(world.run_with(ticket, |repo| repo.no_ci = true), done());
    assert!(world.record(ticket).iter().any(|name| name == "merge.done"));

    let world = World::new();
    let ticket = no_checks_at_the_pushed_head(&world);
    // The flag can be turned back off while the head is still waiting.
    let mut pending = FakeCodeHost::snapshot(&sha("c1"), CheckState::Pending);
    world
        .code_host
        .set_pr(PrNumber(1), pending.clone())
        .unwrap();
    assert!(matches!(
        world.run_with(ticket, |repo| repo.no_ci = true).outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            on: Wait::ChecksPending
        }
    ));
    pending.checks.clear();
    pending.mergeable = Mergeable::Unknown;
    world.code_host.set_pr(PrNumber(1), pending).unwrap();
    assert_eq!(world.run(ticket).outcome, no_checks_wait());
    world.clock.advance(CI_START + Duration::from_secs(90));
    assert!(
        matches!(world.run(ticket).outcome, Outcome::Park(report) if report.reason == ParkReason::CiMissing)
    );
}

#[test]
fn turning_no_ci_off_during_the_merge_check_prevents_the_merge() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let world = World::new();
    let ticket = no_checks_at_the_pushed_head(&world);
    let flag = Arc::new(AtomicBool::new(true));
    let changed = flag.clone();
    world.jobs.on_start(JobKind::Check, move |_| {
        changed.store(false, Ordering::SeqCst)
    });
    let mut conductor = world.conductor("lane-a");
    conductor.repo_mut().no_ci = true;
    conductor.repo_mut().merge_check = Some("merge-check".into());
    let base = conductor.config.clone();
    let fresh = || {
        let mut config = (*base).clone();
        config.repos.get_mut(REPO).unwrap().no_ci = flag.load(Ordering::SeqCst);
        Arc::new(config)
    };
    conductor.fresh = Some(&fresh);
    let result = conductor.run(ticket).unwrap();
    assert!(!flag.load(Ordering::SeqCst));
    assert!(
        matches!(
            result.outcome,
            Outcome::Wait {
                step: Step::Merge,
                on: Wait::Pr(PrWait::NoChecks { .. })
            }
        ),
        "{result:?}"
    );
    assert!(!world.record(ticket).iter().any(|name| name == "merge.done"));
    world.clock.advance(CI_START + Duration::from_secs(90));
    let result = conductor.run(ticket).unwrap();
    assert!(
        matches!(result.outcome, Outcome::Park(ref report)
            if report.step == Step::Merge && report.reason == ParkReason::CiMissing),
        "{result:?}"
    );
}

#[test]
fn no_ci_does_not_ignore_pending_failed_or_conflicting_heads() {
    let world = World::new();
    let ticket = no_checks_at_the_pushed_head(&world);
    world
        .code_host
        .set_pr(
            PrNumber(1),
            FakeCodeHost::snapshot(&sha("c1"), CheckState::Pending),
        )
        .unwrap();
    assert!(matches!(
        world.run_with(ticket, |repo| repo.no_ci = true).outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            on: Wait::ChecksPending
        }
    ));
    let failed = FakeCodeHost::snapshot(&sha("c1"), CheckState::Failed);
    world.code_host.set_pr(PrNumber(1), failed).unwrap();
    let report = world.run_with(ticket, |repo| repo.no_ci = true);
    assert_ne!(report.outcome, Outcome::Done);
    assert!(!world.record(ticket).iter().any(|name| name == "merge.done"));

    let world = World::new();
    let ticket = no_checks_at_the_pushed_head(&world);
    conflict_on(&world, "c1");
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    world.run_with(ticket, |repo| repo.no_ci = true);
    assert!(
        world
            .record(ticket)
            .iter()
            .any(|name| name == "wait_ci.merged_main")
    );
}

#[test]
fn a_pr_with_no_check_parks_as_ci_missing_once_the_window_has_run_out() {
    let world = World::new();
    let ticket = no_checks_at_the_pushed_head(&world);

    // Exactly the window after the push is not yet older than it: a wait.
    world.clock.advance(CI_START);
    let record = world.record(ticket);
    assert_eq!(world.run(ticket).outcome, no_checks_wait());
    assert_eq!(world.record(ticket), record);

    // Past it: parked, with the short sha and the whole minutes, floored.
    world.clock.advance(Duration::from_secs(90));
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::WaitCi);
    assert_eq!(report.reason, ParkReason::CiMissing);
    assert_eq!(report.seen, NO_RUN_IN_16);
    let last = world.store.events(ticket).unwrap().pop().unwrap();
    assert_eq!(last.name, "parked");
    assert_eq!(last.payload["reason"], "ci_missing");
}

/// parks.md section 2: the `ci_missing` park says the changed paths were
/// ignored only when the workflows' filters drop every one of them; a path a
/// filter lets through, or a workflow with no filter, is "no run was created".
#[test]
fn a_ci_missing_park_says_whether_the_workflows_ignored_every_changed_path() {
    let filtered = "on:\n  pull_request:\n    paths-ignore:\n      - 'docs/**'\n";
    let bare = "on: push\n";
    let cases = [
        (
            vec![filtered, filtered],
            vec!["docs/a.md"],
            "every changed path is ignored by the workflows",
        ),
        (
            vec![filtered, bare],
            vec!["docs/a.md"],
            "no workflow run was created for c1",
        ),
        // A path the filter does not ignore: a run was due.
        (
            vec![filtered, filtered],
            vec!["docs/a.md", "src/lib.rs"],
            "no workflow run was created for c1",
        ),
    ];
    for (workflows, changed, cause) in cases {
        let world = World::new();
        let ticket = no_checks_at_the_pushed_head(&world);
        world.git.set_workflows(&workflows);
        world.git.set_changed_paths(&changed);
        world.clock.advance(CI_START + Duration::from_secs(90));
        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::CiMissing);
        assert!(
            report.seen.starts_with(&format!("{cause}; ")),
            "{}",
            report.seen
        );
    }
}

#[test]
fn a_pr_with_a_check_never_parks_however_old_the_push() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);

    world.clock.advance(Duration::from_secs(10 * 60 * 60));
    assert_eq!(
        world.run(ticket).outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            on: Wait::ChecksPending,
        }
    );
}

#[test]
fn a_required_check_github_has_not_created_yet_is_pending_until_it_passes() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.code_host.open_with(CheckState::Passed);
    let mut conductor = world.conductor("lane-a");
    conductor.repo_mut().required_checks = vec!["ci".to_string()];
    conductor.repo_mut().added_checks = vec![yard::config::AddedCheck {
        name: "late".to_string(),
        decision: "D-1-1".to_string(),
    }];

    // `ci` passed and `late` is not listed yet: CI is not green.
    let pending = Outcome::Wait {
        step: Step::WaitCi,
        on: Wait::ChecksPending,
    };
    assert_eq!(conductor.run(ticket).unwrap().outcome, pending);
    assert!(!world.record(ticket).contains(&"wait_ci.done".to_string()));

    let mut snapshot = FakeCodeHost::snapshot(&sha("c1"), CheckState::Passed);
    snapshot.checks.push(Check {
        name: "late".to_string(),
        state: CheckState::Passed,
        run: None,
        queued: false,
        platform: None,
        conclusion: CheckState::Passed.conclusion(),
    });
    world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
    assert_eq!(conductor.run(ticket).unwrap(), done());
}

/// A conductor for a repo whose PRs open as drafts labelled `yard`. The
/// draft waits for `ci` only; once ready, for `ci` and the added `late`.
pub(super) fn draft_conductor(world: &World) -> Conductor<'_> {
    let mut conductor = world.conductor("lane-a");
    conductor.repo_mut().required_checks = vec!["ci".to_string()];
    conductor.repo_mut().added_checks = vec![yard::config::AddedCheck {
        name: "late".to_string(),
        decision: "D-1-1".to_string(),
    }];
    conductor.repo_mut().pull_requests = yard::config::PullRequests {
        draft: true,
        labels: vec!["yard".to_string()],
        draft_checks: vec!["ci".to_string()],
    };
    conductor
}

/// The fake's PR at `c1` with `ci` and `late` both passed.
pub(super) fn late_passed() -> PrSnapshot {
    let mut snapshot = FakeCodeHost::snapshot(&sha("c1"), CheckState::Passed);
    snapshot.checks.push(Check {
        name: "late".to_string(),
        state: CheckState::Passed,
        run: None,
        queued: false,
        platform: None,
        conclusion: CheckState::Passed.conclusion(),
    });
    snapshot
}

#[test]
fn a_draft_pr_is_reviewed_on_its_draft_checks_marked_ready_after_the_last_round_and_merged_on_the_required_ones()
 {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = draft_conductor(&world);

    // `late` is not listed: a draft head is judged on `ci` alone, so it goes
    // to review, and the PR is marked ready after the last round. The merge
    // then waits for `late`.
    let report = conductor.run(ticket).unwrap();
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                on: Wait::ChecksPending,
                ..
            }
        ),
        "{report:?}"
    );
    let opened = &world.code_host.opened()[0];
    assert!(opened.draft);
    assert_eq!(opened.labels, ["yard"]);
    assert_eq!(world.code_host.marked_ready(), [PrNumber(1)]);
    assert!(!world.code_host.is_draft(PrNumber(1)));
    let record = world.record(ticket);
    let at = |name: &str| record.iter().position(|n| n == name).unwrap();
    assert!(at("wait_ci.done") < at("review.done"));
    assert!(record.iter().rposition(|n| n == "review.done").unwrap() < at("pr.ready"));
    assert!(!record.contains(&"merge.done".to_string()), "{record:?}");

    // Another pass with `late` still missing waits again and marks nothing.
    conductor.run(ticket).unwrap();
    assert_eq!(world.code_host.marked_ready(), [PrNumber(1)]);
    assert!(!world.record(ticket).contains(&"merge.done".to_string()));

    world.code_host.set_pr(PrNumber(1), late_passed()).unwrap();
    assert_eq!(conductor.run(ticket).unwrap(), done());
    let pr = world.code_host.fetch_pr(REPO, PrNumber(1)).unwrap();
    assert_eq!(pr.state, PrState::Merged);
    assert_eq!(world.code_host.marked_ready(), [PrNumber(1)]);
}

#[test]
fn a_pr_that_is_ready_on_github_is_judged_on_the_required_checks_whatever_yards_record_says() {
    // Fiber's names: a draft reports `ci-draft`, a ready PR `ci`. A PR made
    // ready by hand, or adopted ready, never shows `ci-draft`, so judging it
    // on `draft_checks` would wait for ever.
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let mut conductor = draft_conductor(&world);
    conductor.repo_mut().pull_requests.draft_checks = vec!["ci-draft".to_string()];

    let report = conductor.run(ticket).unwrap();
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                on: Wait::ChecksPending,
                ..
            }
        ),
        "{report:?}"
    );
    assert!(world.code_host.is_draft(PrNumber(1)));

    // Someone marks it ready; GitHub reruns CI, which reports `ci` and `late`.
    world.code_host.mark_ready(REPO, PrNumber(1)).unwrap();
    world.code_host.set_pr(PrNumber(1), late_passed()).unwrap();
    assert_eq!(conductor.run(ticket).unwrap(), done());
    assert!(world.record(ticket).contains(&"pr.ready".to_string()));
    let pr = world.code_host.fetch_pr(REPO, PrNumber(1)).unwrap();
    assert_eq!(pr.state, PrState::Merged);
}

#[test]
fn a_repo_without_pull_requests_opens_its_pr_ready_and_marks_nothing() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    assert_eq!(world.run(ticket), done());
    let opened = &world.code_host.opened()[0];
    assert!(!opened.draft);
    assert!(opened.labels.is_empty());
    assert!(world.code_host.marked_ready().is_empty());
    assert!(!world.record(ticket).contains(&"pr.ready".to_string()));
}

#[test]
fn a_refused_mark_ready_parks_ready_failed_to_switchyard_with_githubs_answer() {
    use yard::ports::github::fake::ReadyFailure;
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = draft_conductor(&world);
    world.code_host.fail_next_ready(ReadyFailure::Refused);

    let report = conductor.run(ticket).unwrap();
    let Outcome::Park(park) = report.outcome else {
        panic!("{report:?}");
    };
    assert_eq!(park.step, Step::Merge);
    assert_eq!(park.reason, ParkReason::ReadyFailed);
    assert!(park.seen.contains("GitHub answered 403"), "{}", park.seen);
    assert!(world.code_host.marked_ready().is_empty());
    let parks = world.store.parks().unwrap();
    assert_eq!(parks[0].reason, "ready_failed");
    assert_eq!(parks[0].taker, "switchyard");
}

#[test]
fn a_transient_mark_ready_failure_is_tried_once_more_then_parks() {
    use yard::ports::github::fake::ReadyFailure;
    // Once: a wait, and the next pass marks it ready.
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = draft_conductor(&world);
    world.code_host.fail_next_ready(ReadyFailure::Transient);
    let report = conductor.run(ticket).unwrap();
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                step: Step::Merge,
                on: Wait::RateLimited(_),
            }
        ),
        "{report:?}"
    );
    assert!(world.record(ticket).contains(&"pr.ready_retry".to_string()));
    conductor.run(ticket).unwrap();
    assert_eq!(world.code_host.marked_ready(), [PrNumber(1)]);

    // Twice in a row: the second parks `ready_failed`.
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let conductor = draft_conductor(&world);
    world.code_host.fail_next_ready(ReadyFailure::Transient);
    world.code_host.fail_next_ready(ReadyFailure::Transient);
    conductor.run(ticket).unwrap();
    let report = conductor.run(ticket).unwrap();
    let Outcome::Park(park) = report.outcome else {
        panic!("{report:?}");
    };
    assert_eq!(park.reason, ParkReason::ReadyFailed);
    assert!(park.seen.contains("GitHub answered 502"), "{}", park.seen);
}

#[test]
fn an_unpark_gives_ci_the_full_window_again() {
    let world = World::new();
    let ticket = no_checks_at_the_pushed_head(&world);

    world.clock.advance(Duration::from_secs(20 * 60));
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Park(report) if report.reason == ParkReason::CiMissing
    ));

    // The window starts at the unpark: 14 minutes later still a wait.
    world
        .store
        .append_event(ticket, "unparked", &serde_json::json!({"by": "test"}))
        .unwrap();
    world.clock.advance(Duration::from_secs(14 * 60));
    assert_eq!(world.run(ticket).outcome, no_checks_wait());

    // Two more minutes and the window has run out again.
    world.clock.advance(Duration::from_secs(2 * 60));
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::CiMissing);
    assert_eq!(report.seen, NO_RUN_IN_16);
}

#[test]
fn an_unpark_that_lands_between_the_window_check_and_the_park_gives_ci_the_window_again() {
    // Read 4 after the arm is the CI window check's clock read: the pass has
    // read the record and is about to park. The unpark commits there.
    let (world, hook) = racing_world(4);
    let ticket = world.ticket(TicketKind::Task, &[]);
    hook.ticket.set(ticket).unwrap();
    world.code_host.open_with(CheckState::Pending);
    world.run(ticket);
    no_checks_at(&world, Mergeable::Unknown);

    // Past the window: the pass sees the window run out, and the unpark that
    // lands as it does starts the window again. The result is a wait.
    hook.armed.store(true, Ordering::SeqCst);
    world.clock.advance(CI_START + Duration::from_secs(90));
    assert_eq!(world.run(ticket).outcome, no_checks_wait());
    assert_eq!(world.record(ticket).last().unwrap(), "unparked");

    world.clock.advance(CI_START + Duration::from_secs(60));
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.seen, NO_RUN_IN_16);
}

#[test]
fn a_conflicting_pr_with_no_checks_merges_main_and_is_not_ci_missing() {
    let world = World::new();
    let ticket = no_checks_at_the_pushed_head(&world);
    conflict_on(&world, "c1");
    world.clock.advance(Duration::from_secs(60 * 60));
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));

    let report = world.run(ticket);
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                on: Wait::Pr(PrWait::StaleHead { .. })
            }
        ),
        "{report:?}"
    );
    assert!(
        world
            .record(ticket)
            .iter()
            .any(|name| name == "wait_ci.merged_main")
    );
    // The window ran out an hour ago, yet nothing was parked.
    assert!(!world.record(ticket).iter().any(|name| name == "parked"));
}

#[test]
fn an_unknown_pr_with_no_checks_and_a_conflicting_base_repairs_instead_of_parking() {
    let world = World::new();
    let ticket = no_checks_at_the_pushed_head(&world);
    conflict_against(&world, 1);
    world.clock.advance(CI_START + Duration::from_secs(60));

    let report = world.run(ticket);
    assert!(!matches!(report.outcome, Outcome::Park(_)), "{report:?}");
    assert!(
        world
            .record(ticket)
            .iter()
            .any(|name| name == "merge.repaired")
    );
}

#[test]
fn an_unreadable_base_does_not_park_a_no_checks_pr() {
    let world = World::new();
    let ticket = no_checks_at_the_pushed_head(&world);
    world.clock.advance(CI_START + Duration::from_secs(60));
    world.git.fail_next_conflict_probe(PortError::Failed {
        port: "git",
        message: "fetch failed".to_string(),
    });

    let error = world.conductor("lane-a").run(ticket).unwrap_err();
    assert!(error.to_string().contains("fetch failed"), "{error}");
    assert!(!world.record(ticket).iter().any(|name| name == "parked"));
}

#[test]
fn an_unavailable_worker_waits_instead_of_failing_the_ci_wait() {
    let world = World::new();
    let ticket = no_checks_at_the_pushed_head(&world);
    world.clock.advance(CI_START + Duration::from_secs(60));
    world.git.fail_next_conflict_probe(PortError::HostDown {
        host: "mac".to_string(),
    });

    assert_eq!(
        world.run(ticket).outcome,
        Outcome::Wait {
            step: Step::WaitCi,
            on: Wait::HostDown("mac".to_string()),
        }
    );
    assert!(!world.record(ticket).iter().any(|name| name == "parked"));
}

#[test]
fn an_unknown_pr_relocates_the_worktree_before_checking_main() {
    let world = World::new();
    let ticket = no_checks_at_the_pushed_head(&world);
    let recorded = world.git.worktree(REPO, ticket).unwrap();
    let worktree = Worktree {
        path: "/elsewhere/worktrees/example/widgets/t-1".into(),
        branch: recorded.branch,
    };
    world.git.locate_next(Located::Rerooted {
        worktree: worktree.clone(),
        commit: sha("c1"),
    });
    world.clock.advance(CI_START + Duration::from_secs(60));

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected ci_missing after relocation");
    };
    assert_eq!(report.reason, ParkReason::CiMissing);
    let events = world.store.events(ticket).unwrap();
    let rerooted = events
        .iter()
        .find(|event| event.name == "worktree.rerooted")
        .unwrap();
    assert_eq!(
        rerooted.payload["worktree"]["path"],
        worktree.path.to_str().unwrap()
    );
}

#[test]
fn a_pr_with_no_run_and_an_unknown_mergeable_state_parks_ci_missing_naming_it() {
    // t-596 (D-596-1): the snapshot has no UNKNOWN mergeable state, so the park
    // cannot name it, and a conflict GitHub has not yet computed reads as none.
    let world = World::new();
    let ticket = no_checks_at_the_pushed_head(&world);
    world.clock.advance(CI_START + Duration::from_secs(60));
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::CiMissing);
    assert!(
        report.seen.contains("mergeable state: UNKNOWN"),
        "{}",
        report.seen
    );
}

#[test]
fn a_mergeable_pr_with_no_run_parks_ci_missing_without_naming_its_mergeable_state() {
    let world = World::new();
    let ticket = no_checks_at_the_pushed_head(&world);
    no_checks_at(&world, Mergeable::Mergeable);
    world.clock.advance(CI_START + Duration::from_secs(60));
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::CiMissing);
    assert!(!report.seen.contains("mergeable state"), "{}", report.seen);
}

#[test]
fn a_pr_unknown_at_one_poll_and_conflicting_at_the_next_merges_main_at_once() {
    // t-596 (D-596-1): each CI-wait poll reads the mergeable state again; a
    // conflict goes to a merge of main with no park and no wait for the window.
    let world = World::new();
    let ticket = no_checks_at_the_pushed_head(&world);
    world.clock.advance(Duration::from_secs(60));
    assert_eq!(world.run(ticket).outcome, no_checks_wait());

    no_checks_at(&world, Mergeable::Conflicting);
    world.git.set_merge_main(MergeMain::Merged(sha("m1")));
    world.clock.advance(Duration::from_secs(60));
    let report = world.run(ticket);
    assert!(
        matches!(
            report.outcome,
            Outcome::Wait {
                step: Step::WaitCi,
                on: Wait::Pr(PrWait::StaleHead { .. })
            }
        ),
        "{report:?}"
    );
    let record = world.record(ticket);
    assert!(record.iter().any(|name| name == "wait_ci.merged_main"));
    assert!(!record.iter().any(|name| name == "parked"));
}

pub(super) fn open_pr(worktree: &Worktree, head: &str) -> OpenPr {
    OpenPr {
        draft: false,
        labels: Vec::new(),
        repo: REPO.to_string(),
        branch: worktree.branch.clone(),
        head: sha(head),
        title: "Add the widget".to_string(),
        body: String::new(),
    }
}

#[test]
fn a_failed_job_parks_with_a_report_and_the_next_pass_tries_the_step_again() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, JobOutput::None);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert_eq!(
        report.seen,
        "the local check on c1 failed with no exit recorded"
    );
    assert_eq!(report.logs, ["logs/job-3.log"]);

    // The report is the last thing in the record.
    let last = world.store.events(ticket).unwrap().pop().unwrap();
    assert_eq!(last.name, "parked");
    assert_eq!(last.payload["step"], "check");
    assert_eq!(last.payload["reason"], "job_failed");
    assert_eq!(last.payload["logs"][0], "logs/job-3.log");

    // A park is a record, not a state: the next pass reruns the check.
    assert_eq!(world.run(ticket), done());
    let record = world.record(ticket);
    assert_eq!(
        record[..5],
        [
            "claim.done",
            "questions.done",
            "build.done",
            "parked",
            "check.done"
        ]
    );
    assert_eq!(record.last().unwrap(), "after_merge.done");
}

/// A ticket parked at its check, whose next pass runs where its recorded
/// worktree is not: another host, or roots that changed.
pub(super) fn parked_at_check(world: &World) -> TicketId {
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Check, JobState::Failed, JobOutput::None);
    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Check);
    ticket
}

#[test]
fn a_worktree_not_where_the_record_has_it_is_rerooted_from_the_pushed_branch() {
    let world = World::new();
    let ticket = parked_at_check(&world);
    let recorded = world.git.worktree(REPO, ticket).unwrap();
    let new = Worktree {
        path: "/elsewhere/worktrees/example/widgets/t-1".into(),
        branch: recorded.branch.clone(),
    };
    world.git.locate_next(Located::Rerooted {
        worktree: new.clone(),
        commit: sha("c1"),
    });

    assert_eq!(world.run(ticket), done());
    let record = world.record(ticket);
    assert_eq!(record[3..6], ["parked", "worktree.rerooted", "check.done"]);
    // The head is the recorded one: nothing moved.
    assert!(
        !record.contains(&"worktree.moved".to_string()),
        "{record:?}"
    );
    let events = world.store.events(ticket).unwrap();
    let rerooted = events
        .iter()
        .find(|event| event.name == "worktree.rerooted")
        .unwrap();
    assert_eq!(rerooted.payload["from"], recorded.path.to_str().unwrap());
    assert_eq!(
        rerooted.payload["worktree"]["path"],
        new.path.to_str().unwrap()
    );
    assert_eq!(rerooted.payload["commit"], "c1");
}

#[test]
fn a_rerooted_worktree_at_another_head_records_both_events_together() {
    let world = World::new();
    let ticket = parked_at_check(&world);
    let recorded = world.git.worktree(REPO, ticket).unwrap();
    let new = Worktree {
        path: "/elsewhere/worktrees/example/widgets/t-1".into(),
        branch: recorded.branch.clone(),
    };
    world.git.locate_next(Located::Rerooted {
        worktree: new,
        commit: sha("c9"),
    });

    assert_eq!(world.run(ticket), done());
    let record = world.record(ticket);
    assert_eq!(
        record[3..7],
        [
            "parked",
            "worktree.rerooted",
            "worktree.moved",
            "check.done"
        ]
    );
}

#[test]
fn a_worktree_not_where_the_record_has_it_with_no_pushed_branch_parks() {
    let world = World::new();
    let ticket = parked_at_check(&world);
    world.git.locate_next(Located::Missing);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Check);
    assert_eq!(report.reason, ParkReason::JobFailed);
    let recorded = world.git.worktree(REPO, ticket).unwrap();
    let seen = format!(
        "no worktree at {} and no pushed branch",
        recorded.path.display()
    );
    assert_eq!(report.seen, seen);
    let record = world.record(ticket);
    assert!(!record.contains(&"worktree.rerooted".to_string()));
    assert!(!record.contains(&"check.done".to_string()), "{record:?}");
}

/// A ticket with a PR open that GitHub shows at a head the record never
/// pushed (`c0`), so judging it asks git for history in the recorded worktree.
fn waiting_on_a_stale_head(world: &World) -> (TicketId, Worktree) {
    let ticket = world.ticket(TicketKind::Task, &[]);
    let worktree = world.git.worktree(REPO, ticket).unwrap();
    let pr = world.code_host.open_pr(&open_pr(&worktree, "c0")).unwrap();
    let job = JobId(1);
    let commit = world.git.commit(&worktree, "t-7: work").unwrap();
    for event in [
        Event::Claimed {
            holder: "lane-a".to_string(),
            worktree: worktree.clone(),
        },
        Event::QuestionsAsked {
            job,
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            node: None,
        },
        Event::Built {
            job,
            commit: commit.clone(),
            node: None,
        },
        Event::Checked {
            job,
            commit: commit.clone(),
            receipt: None,
        },
        Event::Pushed { commit },
        Event::PrOpened { pr },
    ] {
        let (name, payload) = event.to_row().unwrap();
        world.store.append_event(ticket, &name, &payload).unwrap();
    }
    (ticket, worktree)
}

#[test]
fn a_stale_head_read_reroots_a_worktree_that_is_not_where_the_record_has_it() {
    let world = World::new();
    let (ticket, recorded) = waiting_on_a_stale_head(&world);
    let new = Worktree {
        path: "/elsewhere/worktrees/example/widgets/t-1".into(),
        branch: recorded.branch.clone(),
    };
    world.git.locate_next(Located::Rerooted {
        worktree: new,
        commit: sha("c1"),
    });

    // The ancestry of the stale head is read in the re-rooted worktree: the
    // pass is a wait on it, not a failure of git in the old path.
    assert!(matches!(
        world.run(ticket).outcome,
        Outcome::Wait {
            on: Wait::Pr(PrWait::StaleHead { .. }),
            ..
        }
    ));
    assert!(
        world
            .record(ticket)
            .contains(&"worktree.rerooted".to_string())
    );
}

#[test]
fn a_stale_head_read_with_no_worktree_and_no_pushed_branch_parks() {
    let world = World::new();
    let (ticket, recorded) = waiting_on_a_stale_head(&world);
    world.git.locate_next(Located::Missing);

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.reason, ParkReason::JobFailed);
    assert_eq!(
        report.seen,
        format!(
            "no worktree at {} and no pushed branch",
            recorded.path.display()
        )
    );
}

fn hinted_conductor<'a>(world: &'a World, hints: &[(&str, &str)]) -> Conductor<'a> {
    let mut conductor = world.conductor("lane-a");
    conductor.repo_mut().environment_hints = hints
        .iter()
        .map(|(pattern, hint)| yard::config::EnvironmentHint {
            pattern: pattern.to_string(),
            hint: hint.to_string(),
        })
        .collect();
    conductor
}

/// The `seen` of every `parked` row in the ticket's record, oldest first.
fn parked_seens(world: &World, ticket: TicketId) -> Vec<String> {
    let events = world.store.events(ticket).unwrap();
    events
        .iter()
        .filter(|event| event.name == "parked")
        .map(|event| event.payload["seen"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn a_job_failed_park_whose_text_matches_an_environment_hint_records_the_hint() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world
        .jobs
        .script(JobKind::Build, JobState::Failed, JobOutput::None);
    let conductor = hinted_conductor(&world, &[("build", "rerun it outside the session")]);
    let Outcome::Park(report) = conductor.run(ticket).unwrap().outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Build);
    assert_eq!(report.reason, ParkReason::JobFailed);
    let seens = parked_seens(&world, ticket);
    assert_eq!(seens, std::slice::from_ref(&report.seen));
    let text = seens[0]
        .strip_suffix("\nrerun it outside the session")
        .unwrap_or_else(|| panic!("no hint in {:?}", seens[0]));
    assert!(text.contains("build"), "{text}");
}

#[test]
fn a_second_park_with_the_same_text_carries_each_matching_hint_once() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    for _ in 0..2 {
        world
            .jobs
            .script(JobKind::Check, JobState::Failed, JobOutput::None);
    }
    // The first hint's own words hold the second's pattern: matched only
    // against the park's text, the second hint is never added.
    let conductor = hinted_conductor(
        &world,
        &[
            ("no exit recorded", "unpark once the harness note is read"),
            ("harness note", "not matched: only in another hint"),
        ],
    );
    for _ in 0..2 {
        let outcome = conductor.run(ticket).unwrap().outcome;
        assert!(matches!(outcome, Outcome::Park(_)), "{outcome:?}");
    }
    let hinted = "the local check on c1 failed with no exit recorded\n\
                  unpark once the harness note is read";
    assert_eq!(parked_seens(&world, ticket), [hinted, hinted]);
}

#[test]
fn a_park_whose_text_matches_an_environment_hint_records_the_hint_in_seen() {
    let hint = |pattern: &str, hint: &str| yard::config::EnvironmentHint {
        pattern: pattern.to_string(),
        hint: hint.to_string(),
    };
    let hints = vec![
        hint(
            "no exit recorded",
            "set the mark not-harness:widgets and unpark",
        ),
        hint(
            "NO EXIT RECORDED",
            "not matched: the pattern is case-sensitive",
        ),
        hint("disk full", "not matched: not in the park's text"),
    ];
    let seen = "the local check on c1 failed with no exit recorded";
    // The `seen` of the last row of a ticket driven to a failed check.
    let parked_seen = |hints: Vec<yard::config::EnvironmentHint>| {
        let world = World::new();
        let ticket = world.ticket(TicketKind::Task, &[]);
        world
            .jobs
            .script(JobKind::Check, JobState::Failed, JobOutput::None);
        let mut conductor = world.conductor("lane-a");
        conductor.repo_mut().environment_hints = hints;
        let Outcome::Park(report) = conductor.run(ticket).unwrap().outcome else {
            panic!("expected a park");
        };
        let last = world.store.events(ticket).unwrap().pop().unwrap();
        assert_eq!(last.name, "parked");
        assert_eq!(last.payload["seen"], report.seen);
        report.seen
    };

    assert_eq!(
        parked_seen(hints),
        format!("{seen}\nset the mark not-harness:widgets and unpark")
    );
    // A park that matches no hint is written as it was.
    assert_eq!(
        parked_seen(vec![hint("disk full", "free some space")]),
        seen
    );
}

#[test]
fn a_bug_is_diagnosed_first_and_the_build_is_given_the_report() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Bug, &[]);

    assert_eq!(world.run(ticket), done());

    assert_eq!(
        world.record(ticket)[..4],
        [
            "claim.done",
            "questions.done",
            "diagnose.done",
            "build.done"
        ]
    );
    let started = &world.jobs.started()[1..];
    assert_eq!(started[0].kind, JobKind::Diagnose);
    assert_eq!(started[1].kind, JobKind::Build);
    assert!(
        started[1]
            .brief
            .starts_with("Add the widget\n\nIt should hold three items.")
    );
    // The fake's report is no file, so the brief says it cannot be read.
    assert!(
        started[1]
            .brief
            .contains("## Diagnosis report\n\n(the report at logs/job-2.log cannot be read"),
        "{}",
        started[1].brief
    );
}

#[test]
fn a_conflict_with_main_parks_the_ticket_before_any_job_starts() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    world.git.set_merge_main(MergeMain::Conflict {
        main: sha("main1"),
        paths: vec!["src/widget.rs".to_string()],
    });

    let Outcome::Park(report) = world.run(ticket).outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Claim);
    assert_eq!(report.reason, ParkReason::MergeConflict);
    assert_eq!(report.seen, "merging main conflicts in src/widget.rs");
    assert!(!world.git.merging());
    assert_eq!(world.record(ticket), ["parked"]);
    assert_eq!(world.jobs.started(), Vec::new());
}

#[test]
fn rounds_alert_from_round_4_and_round_6_waits_for_an_acknowledgement() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let review = JobOutput::Review {
        blocks_main: Vec::new(),
        findings: vec![(
            "The widget drops its fourth item.".to_string(),
            Cause::Implementation,
        )],
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    // Five verifies in a row leave a finding open: each closes the last and
    // adds a new one, as a finding left open twice parks `finding_stuck`.
    for _ in 0..5 {
        let still_open = JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open: Vec::new(),
            blocks_main: Vec::new(),
            new: vec!["The widget drops its fifth item.".to_string()],
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
            failed: Vec::new(),
        };
        world
            .jobs
            .script(JobKind::Verify, JobState::Succeeded, still_open);
    }

    // Run until something other than GitHub catching up with a push stops it.
    let run_through_pushes = || {
        let mut alerts = Vec::new();
        loop {
            let report = world.run(ticket);
            alerts.extend(report.alerts);
            let Outcome::Wait { on, .. } = &report.outcome else {
                return (report.outcome, alerts);
            };
            let Wait::Pr(PrWait::StaleHead { pushed, .. }) = on else {
                panic!("unexpected wait: {on:?}");
            };
            let caught_up = FakeCodeHost::snapshot(pushed, CheckState::Passed);
            world.code_host.set_pr(PrNumber(1), caught_up).unwrap();
        }
    };
    let fixes = || {
        world
            .job_kinds()
            .iter()
            .filter(|kind| **kind == JobKind::Fix)
            .count()
    };

    // Rounds 4 and 5 alert and run. Round 6 alerts and does not start.
    let (outcome, alerts) = run_through_pushes();
    let Outcome::Park(report) = outcome else {
        panic!("expected a park");
    };
    assert_eq!(report.step, Step::Fix);
    assert_eq!(report.reason, ParkReason::RoundLimit);
    assert_eq!(alerts, [4, 5, 6]);
    assert_eq!(fixes(), 5);

    // A role acknowledges; round 6 runs, with its alert, and the ticket merges.
    let acknowledged = Event::RoundsAcknowledged {
        by: "flywheel".to_string(),
    };
    let (name, payload) = acknowledged.to_row().unwrap();
    world.store.append_event(ticket, &name, &payload).unwrap();
    assert_eq!(run_through_pushes(), (Outcome::Done, vec![6]));
    assert_eq!(fixes(), 6);
}

/// A role settles the last open finding after the pass has read the record
/// and before it appends the `round_limit` park it derived. The stale park
/// must not be written: the ticket goes on to merge.
#[test]
fn a_settle_landing_before_a_round_limit_park_is_not_parked_over() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    one_finding(&world);
    // Each verify closes the open finding and adds one, so none is left open
    // twice.
    for _ in 0..5 {
        let still_open = JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open: Vec::new(),
            blocks_main: Vec::new(),
            new: vec!["Still off by one.".to_string()],
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
            failed: Vec::new(),
        };
        world
            .jobs
            .script(JobKind::Verify, JobState::Succeeded, still_open);
    }
    let verifies = || {
        let kinds = world.job_kinds();
        kinds.iter().filter(|k| **k == JobKind::Verify).count()
    };
    let settle = || {
        // Only the read that precedes the park: five verifies ran, the
        // finding is still open.
        let open: Vec<FindingId> = world
            .store
            .open_findings(ticket)
            .unwrap()
            .iter()
            .map(|finding| finding.id)
            .collect();
        if verifies() < 5 || open.is_empty() {
            return;
        }
        let settled = Event::FindingsSettled {
            findings: open.clone(),
            by: "flywheel".to_string(),
            cause: Some(yard::store::Cause::Disputed),
            ruling: None,
        };
        let (name, payload) = settled.to_row().unwrap();
        world
            .store
            .settle_findings(ticket, &open, &name, &payload)
            .unwrap();
    };
    let github = Limited {
        inner: &world.code_host,
        on_open: Cell::new(false),
        on_read: Cell::new(false),
        after_read: &settle,
        before_open: &|| {},
        before_merge: &|| {},
        refusals: Cell::new(0),
        runs_down: Cell::new(false),
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        code_host: &github,
        ..world.conductor("lane-a")
    };
    let outcome = loop {
        let report = conductor.run(ticket).unwrap();
        let Outcome::Wait { on, .. } = &report.outcome else {
            break report.outcome;
        };
        let Wait::Pr(PrWait::StaleHead { pushed, .. }) = on else {
            panic!("unexpected wait: {on:?}");
        };
        let caught_up = FakeCodeHost::snapshot(pushed, CheckState::Passed);
        world.code_host.set_pr(PrNumber(1), caught_up).unwrap();
    };

    assert_eq!(outcome, Outcome::Done);
    assert!(!world.record(ticket).contains(&"parked".to_string()));
}

/// A role settles one of two stuck findings after the pass has read the
/// record and before it appends the `finding_stuck` park it derived. The park
/// that is written must not name the settled finding.
#[test]
fn a_settle_landing_before_a_stuck_park_leaves_the_settled_finding_out_of_seen() {
    let world = World::publish_first();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let findings = vec![
        (
            "The widget drops its fourth item.".to_string(),
            Cause::Implementation,
        ),
        (
            "The widget leaks its handle.".to_string(),
            Cause::Implementation,
        ),
    ];
    let review = JobOutput::Review {
        findings,
        blocks_main: Vec::new(),
        notes: Vec::new(),
    };
    world
        .jobs
        .script(JobKind::Review, JobState::Succeeded, review);
    for _ in 0..2 {
        let still_open = JobOutput::Verify {
            quotes: quoted(&[FindingId(1), FindingId(2)]),
            reading: None,
            open: vec![FindingId(1), FindingId(2)],
            blocks_main: Vec::new(),
            new: Vec::new(),
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
            failed: Vec::new(),
        };
        world
            .jobs
            .script(JobKind::Verify, JobState::Succeeded, still_open);
    }
    let verifies = || {
        let kinds = world.job_kinds();
        kinds.iter().filter(|k| **k == JobKind::Verify).count()
    };
    let settled = Cell::new(false);
    let settle = || {
        // Once, on the read that precedes the park: two verifies ran.
        if verifies() < 2 || settled.replace(true) {
            return;
        }
        let one = vec![FindingId(1)];
        let event = Event::FindingsSettled {
            findings: one.clone(),
            by: "flywheel".to_string(),
            cause: Some(yard::store::Cause::Disputed),
            ruling: None,
        };
        let (name, payload) = event.to_row().unwrap();
        world
            .store
            .settle_findings(ticket, &one, &name, &payload)
            .unwrap();
    };
    let github = Limited {
        inner: &world.code_host,
        on_open: Cell::new(false),
        on_read: Cell::new(false),
        after_read: &settle,
        before_open: &|| {},
        before_merge: &|| {},
        refusals: Cell::new(0),
        runs_down: Cell::new(false),
    };
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: None,
        code_host: &github,
        ..world.conductor("lane-a")
    };
    let outcome = loop {
        let report = conductor.run(ticket).unwrap();
        let Outcome::Wait { on, .. } = &report.outcome else {
            break report.outcome;
        };
        let Wait::Pr(PrWait::StaleHead { pushed, .. }) = on else {
            panic!("unexpected wait: {on:?}");
        };
        let caught_up = FakeCodeHost::snapshot(pushed, CheckState::Passed);
        world.code_host.set_pr(PrNumber(1), caught_up).unwrap();
    };

    assert!(settled.get());
    let Outcome::Park(report) = outcome else {
        panic!("expected a park, got {outcome:?}");
    };
    assert_eq!(report.reason, ParkReason::FindingStuck);
    let lines: Vec<&str> = report.seen.lines().collect();
    assert_eq!(lines.len(), 2, "{}", report.seen);
    assert!(lines[1].starts_with("2 "), "{}", report.seen);
}

/// t-1767: a head whose check is running records no ticket event, and 50
/// minutes into that run the ticket is not stalled: a pass has just read the
/// check running, and the wait is inside `[waits] ci_minutes`.
#[test]
fn a_ticket_whose_ci_is_still_running_is_not_stalled_at_50_minutes() {
    use super::ci_stall::Waiting;

    let mut waiting = Waiting::new();
    let mut running = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Pending, 1);
    running.checks[0].queued = false;
    waiting
        .world
        .code_host
        .set_pr(PrNumber(1), running)
        .unwrap();
    // The check starts at once: what that records is at minute 0.
    waiting.pass();
    let record = waiting.world.record(waiting.ticket);

    waiting.at(50);
    waiting.pass();
    assert_eq!(
        waiting.world.record(waiting.ticket),
        record,
        "a running check records nothing"
    );
    assert_eq!(waiting.watch(), Vec::<String>::new());
}
