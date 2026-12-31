//! One ticket through the conductor, in process: the in-memory store and the
//! fakes for GitHub, git and the job runner. No network, and no child process
//! but in `lost_hub_live.rs`, whose job's supervisor is the real one.
//!
//! Holds: One ticket through the conductor on fakes.
//!
//! Edit it for: A case for new conductor behaviour.

#[path = "end_to_end/adoption_and_notes.rs"]
mod adoption_and_notes;
#[path = "end_to_end/already_on_main.rs"]
mod already_on_main;
#[path = "end_to_end/branch_findings.rs"]
mod branch_findings;
#[path = "end_to_end/cache_suspect.rs"]
mod cache_suspect;
#[path = "end_to_end/cancelled_run.rs"]
mod cancelled_run;
#[path = "end_to_end/check_failures.rs"]
mod check_failures;
#[path = "end_to_end/check_machines.rs"]
mod check_machines;
#[path = "end_to_end/check_repeat.rs"]
mod check_repeat;
#[path = "end_to_end/ci_ended.rs"]
mod ci_ended;
#[path = "end_to_end/ci_fix.rs"]
mod ci_fix;
#[path = "end_to_end/ci_mac.rs"]
mod ci_mac;
#[path = "end_to_end/ci_merge_save.rs"]
mod ci_merge_save;
#[path = "end_to_end/ci_stall.rs"]
mod ci_stall;
#[path = "end_to_end/ci_verdict.rs"]
mod ci_verdict;
#[path = "end_to_end/ci_wait.rs"]
mod ci_wait;
#[path = "end_to_end/close_and_reruns.rs"]
mod close_and_reruns;
#[path = "end_to_end/close_issue.rs"]
mod close_issue;
#[path = "end_to_end/diagnose_hosts.rs"]
mod diagnose_hosts;
#[path = "end_to_end/direct_fix.rs"]
mod direct_fix;
#[path = "end_to_end/file_size_failures.rs"]
mod file_size_failures;
#[path = "end_to_end/fix_again.rs"]
mod fix_again;
#[path = "end_to_end/fix_cancel.rs"]
mod fix_cancel;
#[path = "end_to_end/fix_ci.rs"]
mod fix_ci;
#[path = "end_to_end/fix_first.rs"]
mod fix_first;
#[path = "end_to_end/flake_policy.rs"]
mod flake_policy;
#[path = "end_to_end/gave_up.rs"]
mod gave_up;
#[path = "end_to_end/group.rs"]
mod group;
#[path = "end_to_end/group_checks.rs"]
mod group_checks;
#[path = "end_to_end/group_parallel.rs"]
mod group_parallel;
#[path = "end_to_end/hand_verdicts.rs"]
mod hand_verdicts;
#[path = "end_to_end/saved_named.rs"]
mod saved_named;
use crate::hermetic;
#[path = "end_to_end/host_checks.rs"]
mod host_checks;
#[path = "end_to_end/job_retries.rs"]
mod job_retries;
#[path = "end_to_end/lost_hub_live.rs"]
mod lost_hub_live;
#[path = "end_to_end/merge_conflicts.rs"]
mod merge_conflicts;
#[path = "end_to_end/merge_diagnosis.rs"]
mod merge_diagnosis;
#[path = "end_to_end/merge_follow_ups.rs"]
mod merge_follow_ups;
#[path = "end_to_end/merge_generated.rs"]
mod merge_generated;
#[path = "end_to_end/merge_lock.rs"]
mod merge_lock;
#[path = "end_to_end/merge_overlap.rs"]
mod merge_overlap;
#[path = "end_to_end/merge_repairs.rs"]
mod merge_repairs;
#[path = "end_to_end/merge_saved_copies.rs"]
mod merge_saved_copies;
#[path = "end_to_end/models_and_titles.rs"]
mod models_and_titles;
#[path = "end_to_end/no_verdict_retries.rs"]
mod no_verdict_retries;
#[path = "end_to_end/nodes_and_second_review.rs"]
mod nodes_and_second_review;
#[path = "end_to_end/placed_check.rs"]
mod placed_check;
#[path = "end_to_end/placed_reviews.rs"]
mod placed_reviews;
#[path = "end_to_end/prefer_different.rs"]
mod prefer_different;
#[path = "end_to_end/publish_first.rs"]
mod publish_first;
#[path = "end_to_end/quarantine.rs"]
mod quarantine;
#[path = "end_to_end/receipts.rs"]
mod receipts;
#[path = "end_to_end/red_main.rs"]
mod red_main;
#[path = "end_to_end/review_first.rs"]
mod review_first;
#[path = "end_to_end/review_notes.rs"]
mod review_notes;
#[path = "end_to_end/review_rule.rs"]
mod review_rule;
#[path = "end_to_end/rewritten.rs"]
mod rewritten;
#[path = "end_to_end/ruled_parks.rs"]
mod ruled_parks;
#[path = "end_to_end/saved_work.rs"]
mod saved_work;
#[path = "end_to_end/second_review_carry.rs"]
mod second_review_carry;
#[path = "end_to_end/slot_waits.rs"]
mod slot_waits;
#[path = "end_to_end/split_receipts.rs"]
mod split_receipts;
#[path = "end_to_end/unanswered_merge.rs"]
mod unanswered_merge;
#[path = "end_to_end/verify_and_close.rs"]
mod verify_and_close;
#[path = "end_to_end/world.rs"]
mod world;

use adoption_and_notes::{description_is, hand_pushed, posts_on};
use check_failures::{
    CHECK, RECEIPT_DAYS, check_ended, checks_done, conflict_against, drive_receipts, local_failure,
    rerun_check, sightings, timed_out, times, with_check_left_running,
};
use ci_wait::{no_checks_at_the_pushed_head, open_pr, parked_at_check};
use close_and_reruns::{
    ci_failed_after_main_moved, failed_not_actions, from_ci_merge, owner_alerts, rerun_then,
};
use job_retries::{LoseClaimOnResult, checked, count, refused, retries, unpark};
use merge_conflicts::{conflicting_at_merge, restart_yardd};
use merge_lock::{
    FORMAT_PIPELINE, MERGE_LOCK, build_named, format_pipelines, gone_at_build,
    main_moves_before_the_merge, merge_checked, repo_of,
};
use merge_repairs::{EditAtPick, file_world};
use models_and_titles::{
    conflict_in_widget, conflict_on, conflicting_at_ci_wait, entry, from_repair, verify_files,
};
use nodes_and_second_review::{
    approve, drive_on, pushed_head, second_review_conductor, second_review_world,
};
use publish_first::PUBLISH_FIRST;
use receipts::{
    append, check_key_command, drive, drive_with, earlier_receipt, empty_report,
    failed_check_awaiting_repair, from_failure, jobs_of, last_park_seq, main_moves_after_the_claim,
    unpark_ruling, unparked_after_a_repair_that_changed_nothing,
};
use red_main::{holders_of, review_worker_runs, trust_on_at, with_limits, world_on_file};
use ruled_parks::place_at;
use verify_and_close::{
    ALL_SUB_STEPS, Hooked, ISSUE, Limited, after_merge, asked_to_close_with_an_open_pr, claim_lost,
    died, one_finding, outlasted,
};
use world::*;

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use yard::conductor::{Conductor, ConductorError, Event, Outcome, ParkReason, Report, Step, Wait};
use yard::config::{Glob, MergeMeasure};
use yard::ports::PortError;
use yard::ports::clock::Clock;
use yard::ports::clock::fake::FakeClock;
use yard::ports::git::fake::{FakeGit, FakeRepair};
use yard::ports::git::{
    Git, Located, MergeMain, Migrations, Remerged, Renumber, Start, Undone, VersionFormat, Worktree,
};
use yard::ports::github::fake::FakeCodeHost;
use yard::ports::github::{
    BaseCi, Check, CheckState, GitHub, IssueClose, Mergeable, OpenPr, PrSnapshot, PrState, PrWait,
    Rerun, Reruns, ReviewStatus, Squash,
};
use yard::ports::job_runner::fake::FakeJobRunner;
use yard::ports::job_runner::{
    Description, JobHandle, JobKind, JobOutput, JobResult, JobRunner, JobSpec, JobState,
    MergeConflict,
};
use yard::store::{
    Cause, Moved, NewTicket, ParkRouting, PostFilter, PostKind, ReceiptKey, Store, StoreError,
    TicketKind, TicketState, command_hash,
};
use yard::types::{CommitSha, FindingId, IssueNumber, JobId, PrNumber, TicketId, Tier, Timestamp};

/// t-161, D-161-1: a push that edits a workflow parks for the holder of the
/// `workflows` grant, and its unpark records the role's push.
mod workflow_edit {
    use super::*;
    use yard::ports::git::WorkflowFile;
    use yard::store::{DecisionKind, NewPost, QuestionBody};

    const CI: &str = "on: push\npermissions:\n  contents: read\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: cargo test\n";
    const PATH: &str = ".github/workflows/ci.yml";

    /// A world whose store reads the remote branch's head from `remote`.
    fn world(remote: Arc<Mutex<Option<CommitSha>>>) -> World {
        let mut world = World::new();
        let store = std::mem::replace(
            &mut world.store,
            Store::in_memory(world.clock.clone()).unwrap(),
        );
        world.store = store.with_branch_heads(Arc::new(move |repo, branch| {
            assert_eq!(repo, REPO);
            assert!(!branch.is_empty());
            Ok(remote.lock().unwrap().clone())
        }));
        world
    }

    fn file(head: &str, remote: Option<&str>) -> WorkflowFile {
        WorkflowFile {
            path: PATH.to_string(),
            head: Some(head.to_string()),
            remote: remote.map(str::to_string),
            base: Some(CI.to_string()),
        }
    }

    fn held(world: &World, ticket: TicketId) -> serde_json::Value {
        let rows = world.store.events(ticket).unwrap();
        rows.into_iter()
            .rfind(|row| row.name == "push.held")
            .unwrap()
            .payload
    }

    fn refused(world: &World, ticket: TicketId) -> String {
        match world.store.unpark(ticket, "switchyard", || Ok(())) {
            Err(StoreError::Refused { reason, .. }) => reason,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    #[test]
    fn a_workflow_edit_parks_before_the_push_and_its_unpark_goes_on_at_the_pr() {
        let remote = Arc::new(Mutex::new(None));
        let world = world(remote.clone()).publishing_first();
        let ticket = world.ticket(TicketKind::Task, &[]);
        let edited = CI.replace("cargo test", "cargo test --all");
        world.git.set_workflow_files(&[file(&edited, None)]);

        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.step, Step::Push);
        assert_eq!(report.reason, ParkReason::WorkflowEdit);
        assert!(report.seen.contains(PATH), "{}", report.seen);
        assert!(report.seen.contains("--workflows"), "{}", report.seen);
        assert_eq!(world.git.pushed(), Vec::<CommitSha>::new());
        assert_eq!(
            world.record(ticket)[3..],
            ["check.done", "push.held", "parked"]
        );
        // The park alert's Cause names the held workflow.
        let parks = world.store.parks().unwrap();
        assert_eq!(parks[0].cause, format!("it edits {PATH}"));
        let payload = held(&world, ticket);
        assert_eq!(payload["commit"], "c1");
        assert_eq!(payload["paths"], serde_json::json!([PATH]));
        assert_eq!(payload["question"], serde_json::Value::Null);

        // The role has not pushed, or pushed something else: refused, naming
        // both heads.
        assert!(refused(&world, ticket).contains("workflow push is not recorded"));
        *remote.lock().unwrap() = Some(sha("c0"));
        let reason = refused(&world, ticket);
        assert!(reason.contains("c0") && reason.contains("c1"), "{reason}");

        // The role pushed the held head: the unpark records the push.
        *remote.lock().unwrap() = Some(sha("c1"));
        world.store.unpark(ticket, "switchyard", || Ok(())).unwrap();
        assert_eq!(
            world.record(ticket)[5..],
            ["parked", "push.done", "unparked"]
        );
        // The release writes the publish node's result as the conductor does.
        let released = world
            .store
            .events(ticket)
            .unwrap()
            .into_iter()
            .rfind(|row| row.name == "push.done")
            .unwrap();
        assert_eq!(released.payload["node"], "publish");
        assert_eq!(released.payload["outcome"], "done");

        // The next pass opens the PR for the role's push. Its fix rounds
        // find the workflow already on the remote and do not park again.
        world
            .git
            .set_workflow_files(&[file(&edited, Some(&edited))]);
        assert_eq!(world.run(ticket), done());
        assert_eq!(world.git.pushed(), Vec::<CommitSha>::new());
        assert_eq!(world.code_host.opened()[0].head, sha("c1"));
        let record = world.record(ticket);
        let at = record.iter().position(|name| name == "unparked").unwrap();
        assert_eq!(record[at + 1], "open_pr.done");
        assert_eq!(record.iter().filter(|name| *name == "parked").count(), 1);
    }

    /// A branch that merged a base whose workflow changed holds those lines
    /// at its head and not on its remote branch: the push compares against
    /// the base, finds no change of the branch's own, and pushes.
    #[test]
    fn a_workflow_change_that_came_from_merging_the_base_is_pushed_not_parked() {
        let remote = Arc::new(Mutex::new(Some(sha("c0"))));
        let world = world(remote);
        let ticket = world.ticket(TicketKind::Task, &[]);
        // The head equals the base's file; the remote branch has the older one.
        let older = CI.replace("cargo test", "cargo test --lib");
        world.git.set_workflow_files(&[file(CI, Some(&older))]);

        assert_eq!(world.run(ticket), done());
        assert_eq!(world.git.pushed(), [sha("c1")]);
        let record = world.record(ticket);
        assert!(!record.contains(&"push.held".to_string()), "{record:?}");
        assert!(!record.contains(&"parked".to_string()), "{record:?}");
    }

    /// The same branch, after it edits the workflow on top of the merged
    /// base, parks: the edit is its own.
    #[test]
    fn a_workflow_edit_on_top_of_a_merged_base_still_parks() {
        let remote = Arc::new(Mutex::new(Some(sha("c0"))));
        let world = world(remote);
        let ticket = world.ticket(TicketKind::Task, &[]);
        let edited = CI.replace("cargo test", "cargo test --all");
        // The remote branch holds the merged base's file.
        world.git.set_workflow_files(&[file(&edited, Some(CI))]);

        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.step, Step::Push);
        assert_eq!(report.reason, ParkReason::WorkflowEdit);
        assert_eq!(world.git.pushed(), Vec::<CommitSha>::new());
        assert_eq!(held(&world, ticket)["paths"], serde_json::json!([PATH]));
    }

    #[test]
    fn a_permissions_change_waits_for_the_owners_approving_answer() {
        let remote = Arc::new(Mutex::new(Some(sha("c1"))));
        let world = world(remote);
        let ticket = world.ticket(TicketKind::Task, &[]);
        let job = CI.replace(
            "    runs-on: ubuntu-latest\n",
            "    runs-on: ubuntu-latest\n    permissions:\n      issues: write\n",
        );
        world.git.set_workflow_files(&[file(&job, None)]);

        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::WorkflowEdit);
        let payload = held(&world, ticket);
        assert_eq!(payload["permissions"], serde_json::json!([PATH]));
        let question = payload["question"].as_i64().unwrap();
        let post = world.store.post(question).unwrap();
        assert_eq!(post.addressee, "owner");
        assert_eq!(post.kind, PostKind::Question);
        let body = QuestionBody::parse(&post.body).unwrap();
        assert!(body.keep_list);
        // The card shows the change against the base branch's file: the
        // job's new block, the scope in words, and the diff.
        assert!(
            body.title
                .ends_with(&format!("{ticket}: a job could write to issues")),
            "{}",
            body.title
        );
        let file = &body.context[0];
        assert!(
            file.contains("jobs:\n  test:\n    permissions:\n      issues: write\n"),
            "{file}"
        );
        assert!(file.contains("- issues is added with write"), "{file}");
        assert!(file.contains("- contents is removed"), "{file}");
        assert!(body.context[1].contains("job test gains issues: write"));
        assert!(body.options.iter().all(|option| !option.recommended));
        assert_eq!(body.diffs[0].path, PATH);
        assert!(body.diffs[0].text.contains("+      issues: write\n"));

        // A ratified team decision, a role's note: neither is the owner's.
        world
            .store
            .record_decision(
                ticket,
                DecisionKind::Team,
                "push it",
                None,
                Some("switchyard"),
                Some("surveyor"),
            )
            .unwrap();
        assert!(refused(&world, ticket).contains("owner's approving answer"));
        let note = world.store.record_answer(
            ticket,
            DecisionKind::Role,
            "switchyard",
            "pushed",
            |_| Ok(Vec::new()),
            |_| vec![("unparked".to_string(), serde_json::json!({}))],
        );
        assert!(matches!(note, Err(StoreError::Refused { .. })), "{note:?}");

        // The owner's console answer approving it lifts the hold.
        let answer = world
            .store
            .new_post(&NewPost {
                sender: "owner".to_string(),
                addressee: Some("yardd".to_string()),
                kind: PostKind::Answer,
                ticket: Some(ticket),
                reply_to: Some(question),
                body: "A. Approve the push".to_string(),
            })
            .unwrap();
        world
            .store
            .record_owner_write(answer.id, "phone", true)
            .unwrap();
        world.store.unpark(ticket, "switchyard", || Ok(())).unwrap();
        let record = world.record(ticket);
        assert_eq!(record[record.len() - 2..], ["push.done", "unparked"]);
    }

    /// A branch that put a workflow back to the base branch's content passes
    /// the blob compare; GitHub may still refuse the push for want of
    /// `workflows`. That parks `workflow_edit` with no question, and the
    /// role's push is recorded at the unpark like any other.
    #[test]
    fn a_push_github_refuses_for_the_workflows_permission_parks_without_a_question() {
        let remote = Arc::new(Mutex::new(None));
        let world = world(remote.clone());
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.git.refuse_next_push_for_workflows();

        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.step, Step::Push);
        assert_eq!(report.reason, ParkReason::WorkflowEdit);
        assert!(report.seen.contains(PATH), "{}", report.seen);
        // No behind-main case was read and no merge made: not blamed on main.
        assert!(!report.seen.contains("behind main"), "{}", report.seen);
        let payload = held(&world, ticket);
        assert_eq!(payload["commit"], "c1");
        assert_eq!(payload["paths"], serde_json::json!([PATH]));
        assert_eq!(payload["question"], serde_json::Value::Null);

        assert!(refused(&world, ticket).contains("workflow push is not recorded"));
        *remote.lock().unwrap() = Some(sha("c1"));
        world.store.unpark(ticket, "switchyard", || Ok(())).unwrap();
        assert_eq!(world.run(ticket), done());
        assert_eq!(world.code_host.opened()[0].head, sha("c1"));
    }

    /// The ticket's record from its build to its first push, each event with
    /// the commit it is bound to and, for a check or review, its verdict.
    fn build_to_push(world: &World, ticket: TicketId) -> Vec<String> {
        let mut steps = Vec::new();
        for row in world.store.events(ticket).unwrap() {
            let text = |key: &str| row.payload[key].as_str();
            if row.name == "job.started"
                || row.name.starts_with("wip.")
                || (steps.is_empty() && row.name != "build.done")
            {
                continue;
            }
            let mut step = row.name.clone();
            step.extend(text("commit").map(|commit| format!(" {commit}")));
            if matches!(row.name.as_str(), "check.done" | "review.done") {
                step.extend(text("outcome").map(|outcome| format!(" {outcome}")));
                step.extend(text("kind").map(|kind| format!(" {kind}")));
            }
            steps.push(step);
            if row.name == "push.done" {
                break;
            }
        }
        steps
    }

    /// A conflict with main before the first push was repaired as `c2`, and
    /// `c2` passed the check and the review of its resolution before it was
    /// pushed. It is the only commit pushed, and nothing was held or parked.
    fn assert_repaired_before_push(world: &World, ticket: TicketId) {
        assert_eq!(
            build_to_push(world, ticket),
            [
                "build.done c1",
                "check.done c1 pass",
                "review.done c1 approved code",
                "review.done c1 approved behaviour",
                "merge.repair_started",
                "build.start_state",
                "merge.repaired c2",
                "merge.resolved c2",
                "check.done c2 pass",
                "review.done c2 approved merge",
                "push.done c2",
            ]
        );
        let record = world.record(ticket);
        assert!(!record.contains(&"push.held".to_string()), "{record:?}");
        assert!(!record.contains(&"parked".to_string()), "{record:?}");
        assert_eq!(world.git.pushed(), [sha("c2")]);
        assert_eq!(world.code_host.opened()[0].head, sha("c2"));
    }

    /// The park text for a first push GitHub refuses on a workflow only
    /// main changed (t-1170).
    const BEHIND: &str = "GitHub refuses a new branch that is behind main on .github/workflows/ci.yml; the branch does not edit it.";

    /// A branch that forked before main edited a workflow, and never
    /// touched it, merges main before its first push: GitHub would refuse
    /// to create it without `workflows`. The merge is pushed, nothing parks
    /// (t-1170, DECISION-t-1170-1).
    #[test]
    fn a_branch_behind_main_on_a_workflow_merges_main_before_its_first_push() {
        let world = world(Arc::new(Mutex::new(None)));
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.git.set_workflow_behind(&[PATH]);
        // Main moves on after the claim and build preflight.
        world
            .git
            .set_merge_main_after(2, MergeMain::Merged(sha("m1")));

        assert_eq!(world.run(ticket), done());
        assert_eq!(world.git.pushed(), [sha("m1")]);
        let record = world.record(ticket);
        assert!(!record.contains(&"push.held".to_string()), "{record:?}");
        assert!(!record.contains(&"parked".to_string()), "{record:?}");
        assert_eq!(
            build_to_push(&world, ticket),
            [
                "build.done c1",
                "check.done c1 pass",
                "review.done c1 approved code",
                "review.done c1 approved behaviour",
                // A clean workflow merge carries the check.
                "wait_ci.merged_main m1",
                "workflow_merge.check_carried m1",
                "push.done m1",
            ]
        );
        assert_eq!(world.code_host.opened()[0].head, sha("m1"));
    }

    /// A conflict in that merge takes the route of any conflict with main:
    /// the merge repair, not a held push (t-1456).
    #[test]
    fn a_branch_behind_main_on_a_workflow_whose_merge_conflicts_is_repaired() {
        let world = world(Arc::new(Mutex::new(None)));
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.git.set_workflow_behind(&[PATH]);
        // Main moves on after the claim and build preflight.
        world.git.set_merge_main_after(
            2,
            MergeMain::Conflict {
                main: sha("main1"),
                paths: vec!["src/lib.rs".to_string()],
            },
        );

        assert_eq!(world.run(ticket), done());
        assert_repaired_before_push(&world, ticket);
    }

    /// A first push GitHub refuses for want of `workflows` on a branch that
    /// edits no workflow, though the read before it saw nothing behind
    /// (main moved in between): main is merged and the merge pushed, with
    /// no park (t-1456).
    #[test]
    fn a_first_push_refused_for_workflows_merges_main_and_pushes_the_merge() {
        let remote = Arc::new(Mutex::new(None));
        let world = world(remote.clone());
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.git.refuse_next_push_for_workflows();
        // Main moves on after the claim and build preflight.
        world
            .git
            .set_merge_main_after(2, MergeMain::Merged(sha("m1")));

        assert_eq!(world.run(ticket), done());
        let record = world.record(ticket);
        assert!(!record.contains(&"push.held".to_string()), "{record:?}");
        assert!(!record.contains(&"parked".to_string()), "{record:?}");
        assert_eq!(
            build_to_push(&world, ticket),
            [
                "build.done c1",
                "check.done c1 pass",
                "review.done c1 approved code",
                "review.done c1 approved behaviour",
                // A clean workflow merge carries the check.
                "wait_ci.merged_main m1",
                "workflow_merge.check_carried m1",
                "push.done m1",
            ]
        );
        assert_eq!(world.git.pushed(), [sha("m1")]);
        assert_eq!(world.code_host.opened()[0].head, sha("m1"));
    }

    /// The same refusal, where the merge of main conflicts: the merge repair
    /// takes it, and no push is held (t-1456).
    #[test]
    fn a_first_push_refused_for_workflows_whose_merge_conflicts_is_repaired() {
        let world = world(Arc::new(Mutex::new(None)));
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.git.refuse_next_push_for_workflows();
        // Main moves on after the claim and build preflight.
        world.git.set_merge_main_after(
            2,
            MergeMain::Conflict {
                main: sha("main1"),
                paths: vec!["src/lib.rs".to_string()],
            },
        );

        assert_eq!(world.run(ticket), done());
        assert_repaired_before_push(&world, ticket);
    }

    /// GitHub refusing the branch after main is merged parks the same way.
    #[test]
    fn a_branch_github_still_refuses_after_merging_main_parks() {
        let world = world(Arc::new(Mutex::new(None)));
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.git.set_workflow_behind(&[PATH]);
        // Main moves on after the claim and build preflight.
        world
            .git
            .set_merge_main_after(2, MergeMain::Merged(sha("m1")));
        world.git.refuse_next_push_for_workflows();

        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::WorkflowEdit);
        assert!(report.seen.starts_with(BEHIND), "{}", report.seen);
        assert_eq!(held(&world, ticket)["commit"], "m1");
    }

    /// `yard unpark --ruling` releases the park like a bare unpark: through
    /// the remote branch check. A branch absent at the park and still absent
    /// is nothing pushed: the ruling is taken, and no push is recorded.
    #[test]
    fn an_unpark_with_a_ruling_checks_the_remote_head_too() {
        let remote = Arc::new(Mutex::new(None));
        let world = world(remote.clone());
        let ticket = world.ticket(TicketKind::Task, &[]);
        let edited = CI.replace("cargo test", "cargo test --all");
        world.git.set_workflow_files(&[file(&edited, None)]);
        world.run(ticket);

        let unpark = || {
            world.store.unpark_with_ruling(
                ticket,
                DecisionKind::Role,
                "switchyard",
                "pushed it",
                None,
                None,
                false,
                None,
                || Ok(()),
            )
        };
        // Pushed elsewhere since the park: refused.
        *remote.lock().unwrap() = Some(sha("c0"));
        assert!(matches!(unpark(), Err(StoreError::Refused { .. })));
        // Still absent: nothing pushed, so the ruling sends it back.
        *remote.lock().unwrap() = None;
        unpark().unwrap();
        let record = world.record(ticket);
        assert_eq!(record[record.len() - 2..], ["parked", "unparked"]);
        world.run(ticket);
        *remote.lock().unwrap() = Some(sha("c2"));
        // Pushed after the send-back: the ruling records the push and goes on.
        unpark().unwrap();
        let record = world.record(ticket);
        assert_eq!(record[record.len() - 2..], ["push.done", "unparked"]);
    }

    /// A confirmed owner answer recorded in a role's session on the ticket,
    /// that holds and names `permissions`, counts as the owner's approval
    /// (identities.md, section 4a, D-269-1). A pending one does not, nor one
    /// naming `spend`, one on another ticket, one naming no keep-list item
    /// (whatever its words), or one the owner retracted.
    #[test]
    fn an_owner_answer_recorded_in_session_lifts_the_permissions_hold() {
        use yard::store::{KeepItem, Terms};
        let remote = Arc::new(Mutex::new(Some(sha("c1"))));
        let world = world(remote);
        let ticket = world.ticket(TicketKind::Task, &[]);
        let other = world.ticket(TicketKind::Task, &[]);
        let job = CI.replace(
            "    runs-on: ubuntu-latest\n",
            "    runs-on: ubuntu-latest\n    permissions:\n      issues: write\n",
        );
        world.git.set_workflow_files(&[file(&job, None)]);
        world.run(ticket);
        let question = held(&world, ticket)["question"].as_i64().unwrap();
        let record_for =
            |on: Option<TicketId>, topic: Option<i64>, item: Option<KeepItem>, for_role: &str| {
                world.clock.advance(std::time::Duration::from_millis(5));
                world
                    .store
                    .record_owner_said_with(
                        &yard::store::OwnerSaid {
                            ticket: on,
                            topic,
                            text: "A. Approve the push",
                            recorded_by: "switchyard",
                            said_at: world.store.now(),
                        },
                        &Terms {
                            asked: Some("May the workflow change be pushed?"),
                            covers: Some("the held push"),
                            keep_list: item,
                            // Pending only when another role is to act on it.
                            for_roles: item.map(|_| for_role.to_string()).into_iter().collect(),
                            ..Terms::default()
                        },
                    )
                    .unwrap()
                    .name()
            };
        let record = |on, topic, item| record_for(on, topic, item, "flywheel");
        let confirm = |name: &str| world.store.confirm_decision(name, "owner").unwrap();
        let waits = |world: &World| refused(world, ticket).contains("owner's approving answer");

        // On the question, with no keep-list item: pending, and confirmed it
        // still approves nothing.
        let words = record(None, Some(question), None);
        assert!(waits(&world));
        confirm(&words);
        assert!(waits(&world));
        for (on, item) in [(ticket, KeepItem::Spend), (other, KeepItem::Permissions)] {
            let name = record(Some(on), None, Some(item));
            confirm(&name);
            assert!(waits(&world), "{name}");
        }
        // For its recorder only, it holds at once and yardd pushes nothing.
        record_for(
            Some(ticket),
            None,
            Some(KeepItem::Permissions),
            "switchyard",
        );
        assert!(waits(&world), "a recorder-only record approves no push");
        let approval = record(Some(ticket), None, Some(KeepItem::Permissions));
        assert!(waits(&world), "pending approves nothing");
        confirm(&approval);
        // The owner takes it back: it no longer counts.
        world.store.retract_decision(&approval, "owner").unwrap();
        assert!(waits(&world));
        let approval = record(Some(ticket), None, Some(KeepItem::Permissions));
        assert!(waits(&world));
        confirm(&approval);
        world.store.unpark(ticket, "switchyard", || Ok(())).unwrap();
        let record = world.record(ticket);
        assert_eq!(record[record.len() - 2..], ["push.done", "unparked"]);
    }

    const RULING: &str = "Leave the workflow as it is; run the new test from the existing job.";

    /// `yard unpark --ruling` by switchyard, as the console's unpark with a
    /// note records it.
    fn rule(world: &World, ticket: TicketId) -> Result<yard::store::Decision, StoreError> {
        world.store.unpark_with_ruling(
            ticket,
            DecisionKind::Role,
            "switchyard",
            RULING,
            None,
            None,
            false,
            None,
            || Ok(()),
        )
    }

    fn ruling_refused(world: &World, ticket: TicketId) -> String {
        match rule(world, ticket) {
            Err(StoreError::Refused { reason, .. }) => reason,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    /// A ticket parked `workflow_edit` at the push of `c1`, with the remote
    /// branch at `remote` when the compare read it.
    fn parked_edit(world: &World, remote: Option<&str>) -> TicketId {
        let ticket = world.ticket(TicketKind::Task, &[]);
        let edited = CI.replace("cargo test", "cargo test --all");
        world.git.set_remote_head(remote);
        world.git.set_workflow_files(&[file(&edited, None)]);
        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::WorkflowEdit);
        ticket
    }

    fn fixes(world: &World) -> Vec<yard::ports::job_runner::JobSpec> {
        world
            .jobs
            .started()
            .into_iter()
            .filter(|spec| spec.kind == JobKind::Fix)
            .collect()
    }

    fn facts(world: &World, ticket: TicketId) -> yard::conductor::Facts {
        let events: Vec<Event> = world
            .store
            .events(ticket)
            .unwrap()
            .iter()
            .map(|row| Event::from_row(row).unwrap())
            .collect();
        yard::conductor::Facts::fold(&events)
    }

    /// parks.md section 3b, the first table's second row: a ruling with
    /// nothing pushed starts one fix job with the ruling and the paths in
    /// its brief. A fix that takes the change out goes to the check and is
    /// pushed with the conductor's token, and it is no review round.
    #[test]
    fn a_ruling_with_nothing_pushed_sends_the_change_back_to_a_fix_job() {
        let remote = Arc::new(Mutex::new(None));
        let world = world(remote.clone());
        let ticket = parked_edit(&world, None);
        assert_eq!(held(&world, ticket)["remote"], serde_json::Value::Null);

        let decision = rule(&world, ticket).unwrap();
        let record = world.record(ticket);
        assert_eq!(record[record.len() - 2..], ["parked", "unparked"]);
        assert_eq!(
            world.store.decisions(ticket).unwrap()[0].name(),
            decision.name()
        );

        // The fix takes the workflow change out.
        world.git.set_workflow_files(&[file(CI, None)]);
        world.run(ticket);
        let fixes = fixes(&world);
        assert_eq!(fixes.len(), 1);
        let brief = &fixes[0].brief;
        assert!(brief.contains(RULING), "{brief}");
        assert!(brief.contains(&decision.name()), "{brief}");
        assert!(
            brief.contains("## The workflow change was sent back"),
            "{brief}"
        );
        assert!(brief.contains(PATH), "{brief}");
        assert!(fixes[0].findings.is_empty());
        let record = world.record(ticket);
        let fixed = record.iter().position(|name| name == "fix.done").unwrap();
        let after = &record[fixed..];
        assert!(after.contains(&"check.done".to_string()), "{record:?}");
        assert!(after.contains(&"push.done".to_string()), "{record:?}");
        assert_eq!(world.git.pushed(), [sha("c2")]);
        assert_eq!(record.iter().filter(|name| *name == "parked").count(), 1);
        // No review asked for it: the round count stays where it was.
        assert_eq!(facts(&world, ticket).fixes, 0);
    }

    /// A fix that keeps the workflow change parks `workflow_edit` again at
    /// the push, holding its own head.
    #[test]
    fn a_fix_that_keeps_the_workflow_change_parks_again() {
        let world = world(Arc::new(Mutex::new(None)));
        let ticket = parked_edit(&world, None);
        rule(&world, ticket).unwrap();

        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::WorkflowEdit);
        assert_eq!(report.step, Step::Push);
        assert_eq!(fixes(&world).len(), 1);
        assert_eq!(held(&world, ticket)["commit"], "c2");
        assert!(world.git.pushed().is_empty());
        assert_eq!(facts(&world, ticket).fixes, 0);
    }

    /// The first row: the remote branch at the held head releases the park
    /// by a plain unpark, or by a ruling, which is kept as the reason and
    /// sends nothing back (t-1061).
    #[test]
    fn a_ruling_after_the_held_head_was_pushed_goes_on_like_a_plain_unpark() {
        let remote = Arc::new(Mutex::new(None));
        let world = world(remote.clone());
        let ticket = parked_edit(&world, None);
        *remote.lock().unwrap() = Some(sha("c1"));

        rule(&world, ticket).unwrap();
        assert!(!world.store.parked(ticket).unwrap());
        let record = world.record(ticket);
        assert_eq!(record[record.len() - 2..], ["push.done", "unparked"]);
        world.git.set_workflow_files(&[file(
            &CI.replace("cargo test", "cargo test --all"),
            Some(&CI.replace("cargo test", "cargo test --all")),
        )]);
        assert_eq!(world.run(ticket), done());
        assert!(fixes(&world).is_empty());
        assert_eq!(world.code_host.opened()[0].head, sha("c1"));
    }

    /// The third row: a plain unpark with nothing pushed is refused, naming
    /// both shas.
    #[test]
    fn a_plain_unpark_with_nothing_pushed_is_refused_naming_both_shas() {
        let remote = Arc::new(Mutex::new(Some(sha("c0"))));
        let world = world(remote);
        let ticket = parked_edit(&world, Some("c0"));
        assert_eq!(held(&world, ticket)["remote"], "c0");

        let reason = refused(&world, ticket);
        assert!(
            reason.contains("at c0") && reason.contains("c1"),
            "{reason}"
        );
        assert_eq!(world.record(ticket).last().unwrap(), "parked");
    }

    /// The fourth row: a commit pushed between the park and the unpark that
    /// is not the held head refuses a plain unpark and a ruling alike,
    /// naming the three shas.
    #[test]
    fn a_push_of_another_commit_since_the_park_is_refused_naming_three_shas() {
        let remote = Arc::new(Mutex::new(Some(sha("c0"))));
        let world = world(remote.clone());
        let ticket = parked_edit(&world, Some("c0"));
        *remote.lock().unwrap() = Some(sha("c9"));

        for reason in [refused(&world, ticket), ruling_refused(&world, ticket)] {
            for named in ["c9", "c1", "c0"] {
                assert!(reason.contains(named), "{named}: {reason}");
            }
        }
        assert!(world.store.decisions(ticket).unwrap().is_empty());
        assert_eq!(world.record(ticket).last().unwrap(), "parked");
        assert!(fixes(&world).is_empty());
    }

    /// The remote at the park is read from `push.held`: after yardd starts
    /// again, whatever git reads now, a ruling with the branch where it was
    /// starts the fix job.
    #[test]
    fn after_a_restart_a_ruling_still_starts_the_fix_job() {
        let remote = Arc::new(Mutex::new(Some(sha("c0"))));
        let world = world(remote);
        let ticket = parked_edit(&world, Some("c0"));
        world.git.set_remote_head(Some("c5"));

        let restarted = restart_yardd(&world);
        rule(&world, ticket).unwrap();
        world.git.set_workflow_files(&[file(CI, None)]);
        restarted.run(&world, ticket).unwrap();
        assert_eq!(fixes(&world).len(), 1);
    }

    /// A `push.held` from before `remote` was kept refuses a ruling: nothing
    /// says whether anything was pushed.
    #[test]
    fn a_push_held_without_the_remote_refuses_a_ruling() {
        let world = world(Arc::new(Mutex::new(None)));
        let ticket = world.ticket(TicketKind::Task, &[]);
        let (name, payload) = Event::Parked(yard::conductor::ParkReport {
            step: Step::Push,
            reason: ParkReason::WorkflowEdit,
            seen: "The push of c1 edits a workflow".to_string(),
            logs: Vec::new(),
        })
        .to_row()
        .unwrap();
        let held = serde_json::json!({
            "commit": "c1",
            "branch": "yard/t-1",
            "paths": [PATH],
            "permissions": [],
            "question": null,
        });
        world
            .store
            .append_event(ticket, "push.held", &held)
            .unwrap();
        world.store.append_event(ticket, &name, &payload).unwrap();

        let reason = ruling_refused(&world, ticket);
        assert!(reason.contains("close the ticket"), "{reason}");
        assert!(reason.contains("push c1"), "{reason}");
        assert!(world.store.decisions(ticket).unwrap().is_empty());
    }

    /// A `permissions:` question the park opened is closed by yardd once the
    /// ticket's next push holds no `permissions:` change, here a push held
    /// again for a workflow edit of another kind.
    #[test]
    fn a_withdrawn_permissions_change_closes_its_question() {
        let world = world(Arc::new(Mutex::new(None)));
        let ticket = world.ticket(TicketKind::Task, &[]);
        let job = CI.replace(
            "    runs-on: ubuntu-latest\n",
            "    runs-on: ubuntu-latest\n    permissions:\n      issues: write\n",
        );
        world.git.set_workflow_files(&[file(&job, None)]);
        world.run(ticket);
        let first = held(&world, ticket)["question"].as_i64().unwrap();
        assert!(world.store.topic(first).unwrap().open);

        rule(&world, ticket).unwrap();
        let edited = CI.replace("cargo test", "cargo test --all");
        world.git.set_workflow_files(&[file(&edited, None)]);
        world.run(ticket);
        assert_eq!(held(&world, ticket)["question"], serde_json::Value::Null);
        let topic = world.store.topic(first).unwrap();
        assert!(!topic.open);
        let closed = topic.replies.last().unwrap();
        assert!(yard::store::resolves(closed), "{closed:?}");
        assert!(closed.body.contains("withdrawn"), "{}", closed.body);
    }

    /// The owner's approval of one park's question does not carry to a
    /// later park: a later `permissions:` change asks again, and its unpark
    /// waits on the new answer.
    #[test]
    fn an_earlier_approving_answer_does_not_satisfy_a_later_park() {
        let remote = Arc::new(Mutex::new(None));
        let world = world(remote.clone());
        let ticket = world.ticket(TicketKind::Task, &[]);
        let job = CI.replace(
            "    runs-on: ubuntu-latest\n",
            "    runs-on: ubuntu-latest\n    permissions:\n      issues: write\n",
        );
        world.git.set_workflow_files(&[file(&job, None)]);
        world.run(ticket);
        let first = held(&world, ticket)["question"].as_i64().unwrap();
        let answer = world
            .store
            .new_post(&NewPost {
                sender: "owner".to_string(),
                addressee: Some("yardd".to_string()),
                kind: PostKind::Answer,
                ticket: Some(ticket),
                reply_to: Some(first),
                body: "A. Approve the push".to_string(),
            })
            .unwrap();
        world
            .store
            .record_owner_write(answer.id, "phone", true)
            .unwrap();

        // A ruling sends the change back; the fix keeps the `permissions:`
        // change, and the push parks again.
        rule(&world, ticket).unwrap();
        world.run(ticket);
        let second = held(&world, ticket)["question"].as_i64().unwrap();
        assert_ne!(second, first);
        let pushed = held(&world, ticket)["commit"].as_str().unwrap().to_string();
        *remote.lock().unwrap() = Some(sha(&pushed));
        assert!(refused(&world, ticket).contains(&format!("question {second}")));
    }

    /// A question also closes when the next push goes through with no
    /// workflow change at all.
    #[test]
    fn a_push_with_no_workflow_change_closes_the_parks_question() {
        let world = world(Arc::new(Mutex::new(None)));
        let ticket = world.ticket(TicketKind::Task, &[]);
        let job = CI.replace(
            "    runs-on: ubuntu-latest\n",
            "    runs-on: ubuntu-latest\n    permissions:\n      issues: write\n",
        );
        world.git.set_workflow_files(&[file(&job, None)]);
        world.run(ticket);
        let question = held(&world, ticket)["question"].as_i64().unwrap();
        rule(&world, ticket).unwrap();
        world.git.set_workflow_files(&[file(CI, None)]);
        world.run(ticket);
        assert_eq!(world.git.pushed(), [sha("c2")]);
        assert!(!world.store.topic(question).unwrap().open);
    }

    /// A ticket parked at its push, then closed: the close's save holds the
    /// workflow change too.
    fn closing_with_edit(world: &World) -> TicketId {
        let ticket = parked_edit(world, None);
        world.git.set_closed_workflows(&[PATH]);
        world
            .store
            .request_close(
                ticket,
                "close.requested",
                &serde_json::json!({"reason": "split into t-9.", "by": "coordinator"}),
            )
            .unwrap();
        ticket
    }

    /// parks.md section 3b, closing the ticket: the save is compared first,
    /// and a workflow change parks `workflow_edit` with no push tried. A
    /// ruling on that park is refused and leaves it as it is (D-262-1); an
    /// unpark before the taker's push is refused by GitHub and leaves the
    /// park with the refusal; an unpark after it saves with yardd's token
    /// and finishes the close, the worktree changed since included.
    #[test]
    fn a_close_whose_save_changes_a_workflow_parks_for_the_taker_and_closes_after_its_push() {
        let world = world(Arc::new(Mutex::new(None)));
        let ticket = closing_with_edit(&world);

        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::WorkflowEdit);
        assert_eq!(report.step, Step::AfterMerge);
        for named in ["refs/yard/closed/t-1", "saved-t-1", PATH] {
            assert!(report.seen.contains(named), "{named}: {}", report.seen);
        }
        assert_eq!(world.git.save_attempts(), 0);
        // D-816-1: yardd's clone keeps the close's commit, so the taker
        // pushes it from there and never needs the lane's host.
        assert!(
            world
                .git
                .parked()
                .contains(&("closed/t-1".to_string(), sha("saved-t-1")))
        );
        let push = format!(
            "git -C 'clones/{REPO}' push origin \
             'refs/yard/parked/closed/t-1:refs/yard/closed/t-1'"
        );
        assert!(report.seen.contains(&push), "{push}: {}", report.seen);
        assert!(!report.seen.contains("yard park bundle"), "{}", report.seen);
        let events = world.store.events(ticket).unwrap();
        let park = events.last().unwrap();
        // The reason's taker, not the closer.
        assert_eq!(park.payload["for"], "switchyard");
        let close_held = events.iter().rfind(|row| row.name == "close.held").unwrap();
        assert_eq!(close_held.payload["commit"], "saved-t-1");
        assert!(world.git.has_worktree(ticket));
        assert_ne!(
            world.store.ticket(ticket).unwrap().state,
            TicketState::Closed
        );

        // D-262-1: a ruling is refused, names both ways on, and the park
        // stays as it is.
        let before = world.store.events(ticket).unwrap().len();
        let reason = ruling_refused(&world, ticket);
        assert!(reason.contains("refs/yard/closed/t-1"), "{reason}");
        assert!(reason.contains("yard park move"), "{reason}");
        assert_eq!(world.store.events(ticket).unwrap().len(), before);
        assert!(world.store.decisions(ticket).unwrap().is_empty());
        assert!(world.store.parked(ticket).unwrap());

        // Unparked before anyone pushed: GitHub refuses the save, and the
        // ticket parks again with the refusal.
        world.store.unpark(ticket, "switchyard", || Ok(())).unwrap();
        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::WorkflowEdit);
        assert!(report.seen.contains("refusing to allow"), "{}", report.seen);
        assert_eq!(world.git.save_attempts(), 1);
        assert!(world.git.has_worktree(ticket));

        // The taker pushes the commit to the ref; the worktree changes
        // after; the unpark saves again and the close goes on.
        world.git.push_closed_by_hand(ticket, &[PATH]);
        world.git.set_uncommitted(&["src/late.rs"]);
        world.store.unpark(ticket, "switchyard", || Ok(())).unwrap();
        world.run(ticket);
        // The save is of the worktree as it is now, not the taker's snapshot.
        assert_eq!(world.git.saved_paths(ticket), vec!["src/late.rs"]);
        let record = world.record(ticket);
        let unparked = record.iter().rposition(|name| name == "unparked").unwrap();
        assert!(
            record[unparked..].contains(&"close.saved".to_string()),
            "{record:?}"
        );
        assert_eq!(record.last().unwrap(), "after_merge.done");
        assert_eq!(world.git.parked(), []);
        assert_eq!(
            world.store.ticket(ticket).unwrap().state,
            TicketState::Closed
        );
        assert!(!world.git.has_worktree(ticket));
    }

    /// A save GitHub refuses for want of `workflows` that the compare did
    /// not foresee parks `workflow_edit` with GitHub's message.
    #[test]
    fn a_save_github_refuses_for_workflows_parks_workflow_edit_with_its_message() {
        let world = world(Arc::new(Mutex::new(None)));
        let ticket = parked_edit(&world, None);
        world
            .store
            .request_close(
                ticket,
                "close.requested",
                &serde_json::json!({"reason": "not wanted.", "by": "coordinator"}),
            )
            .unwrap();
        world.git.refuse_next_save_for_workflows();

        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::WorkflowEdit);
        assert_eq!(report.step, Step::AfterMerge);
        assert!(report.seen.contains("refusing to allow"), "{}", report.seen);
        assert!(report.seen.contains(PATH), "{}", report.seen);
        assert_eq!(world.git.save_attempts(), 1);
    }

    /// `yard park bundle`'s store half: the park's commit and the ref to
    /// push it to, for its taker only; refused on any other park.
    #[test]
    fn a_bundle_is_the_parks_commit_for_its_taker_only() {
        let world = world(Arc::new(Mutex::new(None)));
        let other = world.ticket(TicketKind::Task, &[]);
        let ticket = parked_edit(&world, None);
        let taker = world.store.events(ticket).unwrap().last().unwrap().payload["for"]
            .as_str()
            .unwrap()
            .to_string();

        let (commit, to) = world.store.bundle_commit(ticket, &taker).unwrap();
        assert_eq!(commit, sha("c1"));
        assert_eq!(to, "refs/heads/yard/t-2");
        let refused = world.store.bundle_commit(ticket, "flywheel").unwrap_err();
        assert!(refused.to_string().contains("only its taker"), "{refused}");
        let refused = world.store.bundle_commit(other, &taker).unwrap_err();
        assert!(
            refused.to_string().contains("not parked workflow_edit"),
            "{refused}"
        );

        // The close's park holds the commit its save would have pushed.
        world.git.set_closed_workflows(&[PATH]);
        world
            .store
            .request_close(
                ticket,
                "close.requested",
                &serde_json::json!({"reason": "split.", "by": "coordinator"}),
            )
            .unwrap();
        world.run(ticket);
        let (commit, to) = world.store.bundle_commit(ticket, &taker).unwrap();
        assert_eq!(commit, sha("saved-t-2"));
        assert_eq!(to, "refs/yard/closed/t-2");

        // Released, it holds nothing to bundle.
        world.store.unpark(ticket, &taker, || Ok(())).unwrap();
        assert!(world.store.bundle_commit(ticket, &taker).is_err());
    }

    #[test]
    fn a_new_workflow_with_no_permissions_key_asks_the_owner() {
        let world = world(Arc::new(Mutex::new(None)));
        let ticket = world.ticket(TicketKind::Task, &[]);
        let bare = "on: push\njobs:\n  a:\n    runs-on: x\n";
        world.git.set_workflow_files(&[WorkflowFile {
            path: ".github/workflows/new.yml".to_string(),
            head: Some(bare.to_string()),
            remote: None,
            base: None,
        }]);
        world.run(ticket);
        assert!(held(&world, ticket)["question"].is_i64());
    }

    /// D-816-1: a held push's head is kept in yardd's clone as
    /// `refs/yard/parked/<branch>`; the park names that ref and the push a
    /// role runs from yardd's host. The ref goes once the branch is pushed
    /// with that head.
    #[test]
    fn a_held_push_keeps_its_head_in_yardds_clone_until_the_branch_has_it() {
        let remote = Arc::new(Mutex::new(None));
        let world = world(remote.clone());
        let ticket = world.ticket(TicketKind::Task, &[]);
        let edited = CI.replace("cargo test", "cargo test --all");
        world.git.set_workflow_files(&[file(&edited, None)]);

        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        let branch = format!("yard/{ticket}");
        assert_eq!(world.git.parked(), [(branch.clone(), sha("c1"))]);
        let parked = format!("refs/yard/parked/{branch}");
        let push = format!("git -C 'clones/{REPO}' push origin '{parked}:refs/heads/{branch}'");
        for named in [format!("{parked} at c1"), push] {
            assert!(report.seen.contains(&named), "{named}: {}", report.seen);
        }
        assert_eq!(
            world.record(ticket)[3..],
            [
                "check.done",
                "review.done",
                "review.done",
                "push.held",
                "parked"
            ]
        );

        // The role pushed it from yardd's clone: the next pass drops the ref.
        *remote.lock().unwrap() = Some(sha("c1"));
        world.store.unpark(ticket, "switchyard", || Ok(())).unwrap();
        world
            .git
            .set_workflow_files(&[file(&edited, Some(&edited))]);
        assert_eq!(world.run(ticket), done());
        assert_eq!(world.git.parked(), []);
    }

    /// An approved unpark records `push.done` itself, so no push step runs to
    /// drop the head: the ref is gone by the pass after it, with the ticket
    /// still waiting on CI and nowhere near a merge or a close.
    #[test]
    fn an_approved_unpark_drops_the_kept_head_before_the_ticket_merges() {
        let remote = Arc::new(Mutex::new(None));
        let world = world(remote.clone());
        let ticket = world.ticket(TicketKind::Task, &[]);
        let edited = CI.replace("cargo test", "cargo test --all");
        world.git.set_workflow_files(&[file(&edited, None)]);
        let Outcome::Park(_) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(world.git.parked().len(), 1);

        *remote.lock().unwrap() = Some(sha("c1"));
        world.store.unpark(ticket, "switchyard", || Ok(())).unwrap();
        world
            .git
            .set_workflow_files(&[file(&edited, Some(&edited))]);
        world.code_host.open_with(CheckState::Pending);
        let report = world.run(ticket);
        assert!(matches!(report.outcome, Outcome::Wait { .. }), "{report:?}");
        assert!(world.record(ticket).contains(&"open_pr.done".to_string()));
        assert_eq!(world.git.parked(), []);
    }

    /// D-816-1: a head that never reached yardd's clone is a
    /// `parked_save.failed` event, and the park stands.
    #[test]
    fn a_head_that_does_not_reach_yardds_clone_is_recorded_and_the_park_stands() {
        let world = world(Arc::new(Mutex::new(None)));
        let ticket = world.ticket(TicketKind::Task, &[]);
        let edited = CI.replace("cargo test", "cargo test --all");
        world.git.set_workflow_files(&[file(&edited, None)]);
        world.git.fail_next_save_parked();

        let Outcome::Park(report) = world.run(ticket).outcome else {
            panic!("expected a park");
        };
        assert_eq!(report.reason, ParkReason::WorkflowEdit);
        assert!(report.seen.contains("never arrived"), "{}", report.seen);
        assert!(report.seen.contains("yard park bundle"), "{}", report.seen);
        assert_eq!(
            world.record(ticket)[3..],
            [
                "check.done",
                "review.done",
                "review.done",
                "push.held",
                "parked_save.failed",
                "parked"
            ]
        );
        let events = world.store.events(ticket).unwrap();
        let failed = events
            .iter()
            .find(|row| row.name == "parked_save.failed")
            .unwrap();
        assert_eq!(failed.payload["commit"], "c1");
        assert_eq!(failed.payload["branch"], format!("yard/{ticket}"));
        assert!(world.store.parked(ticket).unwrap());
        assert_eq!(world.git.parked(), []);
    }

    /// D-816-1: closing the ticket deletes the head yardd's clone kept.
    #[test]
    fn a_closed_ticket_drops_the_head_yardds_clone_kept() {
        let world = world(Arc::new(Mutex::new(None)));
        let ticket = parked_edit(&world, None);
        assert_eq!(world.git.parked().len(), 1);
        world
            .store
            .request_close(
                ticket,
                "close.requested",
                &serde_json::json!({"reason": "not wanted.", "by": "coordinator"}),
            )
            .unwrap();
        world.run(ticket);
        assert_eq!(
            world.store.ticket(ticket).unwrap().state,
            TicketState::Closed
        );
        assert_eq!(world.git.parked(), []);
    }
}

/// D-830-1: a close asked for while a pass over the ticket runs waits for
/// that pass (its pass lock) and leaves its job alone; once the pass has
/// ended, the next one stops what is left and closes.
#[test]
fn a_close_waits_for_a_running_pass_and_closes_once_it_has_ended() {
    let world = World::new();
    let ticket = world.ticket(TicketKind::Task, &[]);
    let run = world.store.start_run(ticket, "lane-a").unwrap();
    let job = world
        .store
        .new_job(run, ticket, yard::ports::job_runner::JobKind::Build)
        .unwrap();
    world
        .store
        .request_close(
            ticket,
            "close.requested",
            &serde_json::json!({"reason": "dup", "by": "surveyor"}),
        )
        .unwrap();

    // The running pass: its lock file is held.
    std::fs::create_dir_all(&world.passes).unwrap();
    let lock = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(world.passes.join(format!("{ticket}.lock")))
        .unwrap();
    lock.try_lock().unwrap();

    let waited = world.run(ticket);
    assert!(matches!(
        waited.outcome,
        Outcome::Wait {
            on: Wait::PassRunning,
            ..
        }
    ));
    assert_eq!(world.store.unfinished_jobs(ticket).unwrap().len(), 1);
    assert_eq!(world.store.unfinished_jobs(ticket).unwrap()[0].id, job.id);
    assert_eq!(world.store.ticket(ticket).unwrap().state, TicketState::Open);

    lock.unlock().unwrap();
    world.run(ticket);
    assert!(world.store.unfinished_jobs(ticket).unwrap().is_empty());
    assert_eq!(
        world.store.ticket(ticket).unwrap().state,
        TicketState::Closed
    );
}
