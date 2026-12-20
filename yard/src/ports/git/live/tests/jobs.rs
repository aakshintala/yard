//! Edit jobs' worktrees and branches (harness.md, Edit mode; t-1211): the
//! worktree is made from the base, yardd pushes `job/<id>` from the clone
//! and never forces it, a job with no change pushes nothing, and removing
//! the worktree keeps the branch.

use super::*;

const MESSAGE: &str = "job 5: chief's edit job";

#[test]
fn an_edit_job_pushes_its_work_to_a_new_branch_and_its_removal_keeps_it() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.job_worktree(REPO, 5, "main").unwrap();
    assert_eq!(worktree.branch, "job/5");
    assert_eq!(
        sandbox.run(&worktree.path, &["rev-parse", "HEAD"]),
        sandbox.remote_head("main")
    );
    // The job edits and leaves its change uncommitted; yardd commits it.
    sandbox.write(&worktree.path, "new", "work\n");
    let pushed = sandbox.git.push_job(REPO, 5, "main", MESSAGE).unwrap();
    assert_eq!(pushed.branch.as_deref(), Some("job/5"));
    assert!(
        pushed.diff_stat.contains("1 file changed"),
        "{}",
        pushed.diff_stat
    );
    let head = pushed.head.unwrap();
    assert_eq!(sandbox.remote_head("job/5"), head.0);
    let main = sandbox.remote_head("main");
    assert_ne!(main, head.0, "main is never pushed to");

    sandbox.git.remove_job_worktree(REPO, 5).unwrap();
    assert!(!worktree.path.exists());
    assert_eq!(sandbox.remote_head("job/5"), head.0);
    assert_eq!(sandbox.remote_head("main"), main);
    // The branch is never reused: a second job of that id is refused.
    let error = sandbox.git.job_worktree(REPO, 5, "main").unwrap_err();
    assert!(error.to_string().contains("never reused"), "{error}");
}

#[test]
fn an_edit_job_never_forces_its_branch_over_one_already_there() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.job_worktree(REPO, 6, "main").unwrap();
    // Someone pushes a branch of that name while the job runs.
    let other = sandbox.checkout("other");
    sandbox.run(&other, &["checkout", "--quiet", "-b", "job/6"]);
    sandbox.write(&other, "theirs", "theirs\n");
    sandbox.run(&other, &["add", "theirs"]);
    sandbox.run(&other, &["commit", "--quiet", "-m", "theirs"]);
    sandbox.run(&other, &["push", "--quiet", "origin", "job/6"]);
    let theirs = sandbox.remote_head("job/6");

    sandbox.write(&worktree.path, "mine", "mine\n");
    assert!(sandbox.git.push_job(REPO, 6, "main", MESSAGE).is_err());
    assert_eq!(sandbox.remote_head("job/6"), theirs);
}

#[test]
fn an_edit_job_does_not_fast_forward_a_branch_made_since_its_fetch() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.job_worktree(REPO, 8, "main").unwrap();
    // The same branch appears at the base, an ancestor of the job's head.
    let other = sandbox.checkout("other");
    sandbox.run(
        &other,
        &["push", "--quiet", "origin", "HEAD:refs/heads/job/8"],
    );
    let theirs = sandbox.remote_head("job/8");

    sandbox.write(&worktree.path, "mine", "mine\n");
    assert!(sandbox.git.push_job(REPO, 8, "main", MESSAGE).is_err());
    assert_eq!(sandbox.remote_head("job/8"), theirs);
}

#[test]
fn an_edit_job_with_no_change_pushes_no_branch() {
    let sandbox = Sandbox::new();
    let _worktree = sandbox.git.job_worktree(REPO, 7, "main").unwrap();
    let pushed = sandbox.git.push_job(REPO, 7, "main", MESSAGE).unwrap();
    assert_eq!((pushed.branch, pushed.head), (None, None));
    assert_eq!(pushed.diff_stat, "no change");
    let remote = sandbox.root.join("remote.git");
    assert!(!sandbox.git.exists(&remote, "refs/heads/job/7").unwrap());
    sandbox.git.remove_job_worktree(REPO, 7).unwrap();
}
