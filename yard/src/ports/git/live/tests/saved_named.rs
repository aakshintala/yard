//! Fetching ticket-named saved work into a lane clone.
use super::*;

#[test]
fn named_saved_work_is_fetched_and_expired_work_is_reported() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let remote = sandbox.root.join("remote.git");
    let head = sandbox.run(&remote, &["rev-parse", "refs/heads/main"]);
    sandbox.run(&remote, &["update-ref", "refs/yard/closed/t-1783", &head]);
    let absent = sandbox
        .git
        .run(
            &worktree.path,
            &["show-ref", "--verify", "--quiet", "refs/yard/closed/t-1783"],
        )
        .unwrap();
    assert_ne!(absent.code, Some(0));

    let missing = sandbox.git.fetch_named_saved(&worktree, "Use `refs/yard/closed/t-1783` and refs/yard/closed/t-2084. Again refs/yard/closed/t-1783.").unwrap();
    assert_eq!(missing, ["refs/yard/closed/t-2084"]);
    assert_eq!(
        sandbox.run(&worktree.path, &["rev-parse", "refs/yard/closed/t-1783"]),
        head
    );
}
