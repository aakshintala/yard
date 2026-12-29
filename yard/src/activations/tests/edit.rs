//! `yard job run --edit` (t-1211, harness.md, Edit mode): who may start an
//! edit job, the worktree it runs in, and what yardd does once it ended:
//! the gate, the push of `job/<id>`, the worktree's removal and what
//! `yard job wait` reports.

use super::*;
use crate::ports::git::fake::FakeGit;
use crate::store::{EditResult, Helper};

const CHIEF: &str = "chief";
const REPO: &str = "example/widgets";

/// A harness with a chief, and a fake git whose edit worktrees are real
/// directories under the harness's own directory.
fn with_git() -> (Harness, FakeGit) {
    let h = harness(&format!(
        "[roles.{CHIEF}]\nactivations = false\nchief = true\n"
    ));
    let git = FakeGit::new();
    git.set_job_root(h._dir.join("jobs"));
    (h, git)
}

fn ask(gate: Option<&str>) -> EditAsk {
    EditAsk {
        repo: REPO.to_string(),
        base: None,
        gate: gate.map(str::to_string),
    }
}

fn run(h: &Harness, git: &FakeGit, caller: &str, ask: &EditAsk) -> Result<Helper, String> {
    run_edit_helper(
        &h.store, &h.config, &h.jobs, git, caller, "model-a", "Fix it.", ask,
    )
}

fn end(h: &Harness, helper: &Helper) {
    let log = h._dir.join(format!("log-{}", helper.id.0));
    std::fs::write(&log, "done\n").unwrap();
    h.store
        .finish_helper(
            helper.id,
            JobState::Succeeded,
            &log.display().to_string(),
            (Some(10), &Usage::default()),
            None,
        )
        .unwrap();
}

#[test]
fn the_chief_and_the_owner_run_an_edit_job_in_a_fresh_worktree_and_no_one_else_does() {
    let (h, git) = with_git();
    for caller in [CHIEF, crate::store::OWNER] {
        let helper = run(&h, &git, caller, &ask(None)).unwrap();
        let spec = h.jobs.started().pop().unwrap();
        // Still a helper: `YARD_DELEGATED`, no token, as any other.
        assert_eq!((spec.kind, spec.token), (JobKind::Helper, None));
        assert!(
            spec.worktree.ends_with(format!("job-{}", helper.id.0)),
            "{}",
            spec.worktree.display()
        );
        assert!(spec.worktree.is_dir());
        let (edit, result) = h.store.job_edit(helper.id).unwrap();
        let edit = edit.unwrap();
        // The base defaults to the repo's base branch.
        assert_eq!((edit.repo.as_str(), edit.base.as_str()), (REPO, "main"));
        assert_eq!(result, None);
    }
    let started = h.jobs.started().len();
    for caller in [ROLE, "lane:t-1", "worker:box", "reviewer:x", "admin"] {
        let error = run(&h, &git, caller, &ask(None)).unwrap_err();
        assert!(error.contains("yard job run"), "{caller}: {error}");
    }
    let error = run(
        &h,
        &git,
        CHIEF,
        &EditAsk {
            repo: "someone/else".to_string(),
            ..ask(None)
        },
    )
    .unwrap_err();
    assert!(error.contains("names no repo someone/else"), "{error}");
    assert_eq!(h.jobs.started().len(), started, "no refused job starts");
}

#[test]
fn interrupted_edit_start_names_the_left_worktree() {
    let (h, git) = with_git();
    // Stop once the folder is made, before the job starts.
    git.stop_after_job_worktree();
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run(&h, &git, CHIEF, &ask(Some("true")))
    }));
    assert!(stopped.is_err());
    let helper = h.store.running_caller_helpers().unwrap().pop().unwrap();
    let worktree = h._dir.join("jobs").join(format!("job-{}", helper.id.0));
    // A folder that is not clean is kept with what is in it.
    std::fs::write(worktree.join("stray"), "kept\n").unwrap();
    restart_yardd(&h);
    h.clock.advance(Duration::from_secs(120));
    poll_caller_helpers(&h.store, &h.jobs).unwrap();
    let recovered = h.store.helper(helper.id).unwrap();
    let reason = recovered.reason.unwrap_or_default();
    assert!(
        reason.contains(&worktree.display().to_string()),
        "left worktree {} is not named in failure: {reason}",
        worktree.display()
    );
    // What yardd then does with the ended edit leaves the folder alone.
    let claimed = h.store.claim_ended_edits(h.store.now().0).unwrap();
    let [(id, edit)] = claimed.as_slice() else {
        panic!("{claimed:?}");
    };
    let result = finish_edit(&h.store, &h.config, &git, *id, edit).unwrap();
    assert_eq!((result.gate, result.branch), (None, None));
    let error = result.error.unwrap();
    assert!(error.contains(&edit.worktree), "{error}");
    assert!(worktree.join("stray").is_file());
    assert!(git.job_worktrees_removed().is_empty());
}

#[test]
fn a_worktree_that_cannot_be_made_fails_the_job() {
    let (h, _) = with_git();
    // A git with no root makes no worktree.
    let git = FakeGit::new();
    let error = run(&h, &git, CHIEF, &ask(None)).unwrap_err();
    assert!(error.contains("its worktree could not be made"), "{error}");
    assert!(h.jobs.started().is_empty());
    let jobs = h.store.running_caller_helpers().unwrap();
    assert!(jobs.is_empty(), "{jobs:?}");

    // Making the folder fails after its path was recorded: `yard job wait`
    // has its answer at once.
    let (h, git) = with_git();
    std::fs::write(h._dir.join("jobs"), "in the way").unwrap();
    let error = run(&h, &git, CHIEF, &ask(None)).unwrap_err();
    let id = error
        .strip_prefix("helper job ")
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|id| id.parse().ok())
        .map(crate::types::JobId)
        .unwrap();
    let result = wait_edit(&h.store, id, &mut || true).unwrap();
    let error = result.error.unwrap();
    assert!(error.contains(&format!("job-{}", id.0)), "{error}");
}

#[test]
fn an_ended_edit_job_is_claimed_once_gated_pushed_and_its_worktree_removed() {
    let (h, git) = with_git();
    let helper = run(&h, &git, CHIEF, &ask(Some("test -f fixed && echo built"))).unwrap();
    // Still running: nothing to claim.
    assert!(h.store.claim_ended_edits(0).unwrap().is_empty());
    let worktree = h.jobs.started().pop().unwrap().worktree;
    std::fs::write(worktree.join("fixed"), "yes\n").unwrap();
    end(&h, &helper);

    let claimed = h.store.claim_ended_edits(0).unwrap();
    assert_eq!(claimed.len(), 1);
    // Claimed: a second sweep does not take it again, unless the claim is
    // older than `stale_before`.
    assert!(h.store.claim_ended_edits(0).unwrap().is_empty());
    h.clock.advance(Duration::from_secs(1));
    let now = h.store.now().0;
    assert_eq!(h.store.claim_ended_edits(now).unwrap().len(), 1);

    let (id, edit) = &claimed[0];
    let result = finish_edit(&h.store, &h.config, &git, *id, edit).unwrap();
    let gate = result.gate.clone().unwrap();
    assert!(gate.passed, "{}", gate.tail);
    assert_eq!(gate.tail, "built");
    assert_eq!(result.branch.as_deref(), Some(&*format!("job/{}", id.0)));
    assert_eq!(result.error, None);
    assert_eq!(git.job_branches_pushed(), vec![format!("job/{}", id.0)]);
    assert_eq!(git.job_worktrees_removed(), vec![id.0]);
    assert!(!worktree.exists());
    // Recorded, so no sweep claims it again; the first record stands.
    assert_eq!(h.store.job_edit(*id).unwrap().1, Some(result.clone()));
    h.store.finish_edit(*id, &EditResult::default()).unwrap();
    assert_eq!(h.store.job_edit(*id).unwrap().1, Some(result.clone()));
    h.clock.advance(Duration::from_secs(1));
    assert!(
        h.store
            .claim_ended_edits(h.store.now().0)
            .unwrap()
            .is_empty()
    );

    let done = h.store.helper(*id).unwrap();
    let output = edit_output(&done, &result).unwrap();
    assert_eq!(output.code, 0, "{}", output.text);
    for line in [
        &*format!("branch: job/{} at j{}", id.0, id.0),
        "gate: passed",
        "built",
    ] {
        assert!(output.text.contains(line), "{line}: {}", output.text);
    }
    assert_eq!(output.value["edit"]["gate"]["passed"], true);
}

#[test]
fn a_failed_push_keeps_the_worktree_and_the_result_is_recorded_first() {
    let (h, git) = with_git();
    let helper = run(&h, &git, CHIEF, &ask(None)).unwrap();
    let worktree = h.jobs.started().pop().unwrap().worktree;
    std::fs::write(worktree.join("fixed"), "yes\n").unwrap();
    end(&h, &helper);
    git.fail_job_pushes(true);

    let (id, edit) = h.store.claim_ended_edits(0).unwrap().remove(0);
    let result = finish_edit(&h.store, &h.config, &git, id, &edit).unwrap();
    let error = result.error.clone().unwrap();
    assert!(error.contains("the push failed"), "{error}");
    assert!(error.contains("is kept"), "{error}");
    assert_eq!(result.branch, None);
    // What the job left is still there to push by hand, and the result is
    // recorded, so a restart does not finish it again.
    assert!(worktree.join("fixed").exists());
    assert!(git.job_worktrees_removed().is_empty());
    assert_eq!(h.store.job_edit(id).unwrap().1, Some(result));
}

/// A restart between the recorded result and the worktree's removal, or a
/// removal that failed, leaves the removal to be claimed and done again.
#[test]
fn a_worktree_left_after_its_result_was_recorded_is_removed_at_the_next_claim() {
    let (h, git) = with_git();
    let helper = run(&h, &git, CHIEF, &ask(None)).unwrap();
    let worktree = h.jobs.started().pop().unwrap().worktree;
    std::fs::write(worktree.join("fixed"), "yes\n").unwrap();
    end(&h, &helper);
    // The removal fails: reported in the result, worktree kept.
    git.fail_job_removals(true);
    let (id, edit) = h.store.claim_ended_edits(0).unwrap().remove(0);
    let result = finish_edit(&h.store, &h.config, &git, id, &edit).unwrap();
    let error = result.error.clone().unwrap();
    assert!(error.contains("the worktree was not removed"), "{error}");
    assert!(result.unremoved && worktree.exists());
    // The ended job is not claimed again as an unfinished one, but its
    // removal is, once the claim is stale.
    assert!(h.store.claim_ended_edits(i64::MAX).unwrap().is_empty());
    assert_eq!(h.store.claim_unremoved_edits(0).unwrap().len(), 0);
    h.clock.advance(Duration::from_secs(1));
    git.fail_job_removals(false);
    let left = h.store.claim_unremoved_edits(h.store.now().0).unwrap();
    assert_eq!(left.len(), 1);
    remove_edit_worktree(&h.store, &git, left[0].0, &left[0].1);
    assert!(!worktree.exists());
    let (_, now) = h.store.job_edit(id).unwrap();
    assert!(!now.unwrap().unremoved);
    h.clock.advance(Duration::from_secs(1));
    assert!(
        h.store
            .claim_unremoved_edits(h.store.now().0)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_failed_gate_is_reported_with_its_tail_and_a_job_with_no_change_pushes_nothing() {
    let (h, git) = with_git();
    let helper = run(&h, &git, CHIEF, &ask(Some("echo broke >&2; exit 3"))).unwrap();
    end(&h, &helper);
    let (id, edit) = h.store.claim_ended_edits(0).unwrap().remove(0);
    let result = finish_edit(&h.store, &h.config, &git, id, &edit).unwrap();
    let gate = result.gate.clone().unwrap();
    assert_eq!((gate.passed, gate.tail.as_str()), (false, "broke"));
    assert_eq!(
        (result.branch.as_deref(), result.diff_stat.as_str()),
        (None, "no change")
    );
    assert!(git.job_branches_pushed().is_empty());
    assert_eq!(git.job_worktrees_removed(), vec![id.0]);

    let output = edit_output(&h.store.helper(id).unwrap(), &result).unwrap();
    assert_eq!(output.code, 1);
    for line in [
        "branch: none pushed",
        "diff: no change",
        "gate: failed",
        "broke",
    ] {
        assert!(output.text.contains(line), "{line}: {}", output.text);
    }
}

#[test]
fn a_cancelled_edit_job_skips_its_gate_but_still_pushes_and_is_removed() {
    let (h, git) = with_git();
    // Still running when the cancel comes.
    h.jobs.hold(true);
    let helper = run(&h, &git, CHIEF, &ask(Some("exit 0"))).unwrap();
    let worktree = h.jobs.started().pop().unwrap().worktree;
    std::fs::write(worktree.join("half"), "done\n").unwrap();
    let ended = cancel_helper(&h.store, &h.jobs, helper.id, CHIEF, false).unwrap();
    assert!(ended.cancelled(), "{:?}", ended.reason);
    let (id, edit) = h.store.claim_ended_edits(0).unwrap().remove(0);
    let result = finish_edit(&h.store, &h.config, &git, id, &edit).unwrap();
    assert_eq!(result.gate, None);
    assert!(result.branch.is_some());
    assert_eq!(git.job_worktrees_removed(), vec![id.0]);
}
