//! `reset_keep`: a head pushed from another clone, taken into a lane's
//! worktree without overwriting an edit (t-914).

use super::*;

/// A worktree on `fix/thing` holding `old`, and the head another clone then
/// pushes to that branch on top of it, changing `old`.
fn pushed_from_another_clone(sandbox: &Sandbox) -> (Worktree, CommitSha, CommitSha) {
    let other = sandbox.checkout("other");
    sandbox.run(&other, &["checkout", "--quiet", "-b", "fix/thing"]);
    sandbox.write(&other, "old", "one\n");
    sandbox.run(&other, &["add", "old"]);
    sandbox.run(&other, &["commit", "--quiet", "-m", "first"]);
    sandbox.run(&other, &["push", "--quiet", "origin", "fix/thing"]);
    let worktree = sandbox
        .git
        .worktree_on(REPO, TICKET, "fix/thing")
        .unwrap()
        .unwrap();
    let before = sandbox.git.current_head(&worktree).unwrap();
    sandbox.write(&other, "old", "two\n");
    sandbox.run(&other, &["commit", "--quiet", "-am", "second"]);
    sandbox.run(&other, &["push", "--quiet", "origin", "fix/thing"]);
    let after = CommitSha(
        sandbox
            .run(&other, &["rev-parse", "HEAD"])
            .trim()
            .to_string(),
    );
    (worktree, before, after)
}

#[test]
fn a_head_pushed_from_another_clone_is_fetched_and_the_clean_worktree_moved_to_it() {
    let sandbox = Sandbox::new();
    let (worktree, before, after) = pushed_from_another_clone(&sandbox);
    assert!(sandbox.git.is_ancestor(&worktree, &before, &after).unwrap());
    assert_eq!(sandbox.git.current_head(&worktree).unwrap(), before);

    sandbox.git.reset_keep(&worktree, &after).unwrap();

    assert_eq!(sandbox.git.current_head(&worktree).unwrap(), after);
    assert_eq!(
        fs::read_to_string(worktree.path.join("old")).unwrap(),
        "two\n"
    );
}

#[test]
fn reset_keep_refuses_to_overwrite_an_edit_and_moves_nothing() {
    let sandbox = Sandbox::new();
    let (worktree, before, after) = pushed_from_another_clone(&sandbox);
    assert!(sandbox.git.is_ancestor(&worktree, &before, &after).unwrap());
    sandbox.write(&worktree.path, "old", "mine\n");

    assert!(sandbox.git.reset_keep(&worktree, &after).is_err());

    assert_eq!(sandbox.git.current_head(&worktree).unwrap(), before);
    assert_eq!(
        fs::read_to_string(worktree.path.join("old")).unwrap(),
        "mine\n"
    );
}

#[test]
fn a_captured_head_is_fetched_though_the_branch_was_rewritten_since() {
    let sandbox = Sandbox::new();
    let (worktree, before, after) = pushed_from_another_clone(&sandbox);
    // As GitHub serves a commit by its name.
    let remote = sandbox.root.join("remote.git");
    sandbox.run(
        &remote,
        &["config", "uploadpack.allowAnySHA1InWant", "true"],
    );
    // The branch is put back on the first commit before the fetch: `after`
    // is no longer on it.
    let other = sandbox.root.join("other");
    sandbox.run(
        &other,
        &[
            "push",
            "--quiet",
            "--force",
            "origin",
            &format!("{}:fix/thing", before.0),
        ],
    );

    assert!(sandbox.git.is_ancestor(&worktree, &before, &after).unwrap());
    sandbox.git.reset_keep(&worktree, &after).unwrap();
    assert_eq!(sandbox.git.current_head(&worktree).unwrap(), after);
}

#[test]
fn a_captured_head_already_held_is_used_though_the_branch_was_deleted() {
    let sandbox = Sandbox::new();
    let (worktree, before, after) = pushed_from_another_clone(&sandbox);
    // The first check fetches the captured commit.
    assert!(sandbox.git.is_ancestor(&worktree, &before, &after).unwrap());
    let other = sandbox.root.join("other");
    sandbox.run(
        &other,
        &["push", "--quiet", "origin", "--delete", "fix/thing"],
    );

    // The commit is held: the missing branch is not fetched, so not an error.
    assert!(sandbox.git.is_ancestor(&worktree, &before, &after).unwrap());
    sandbox.git.reset_keep(&worktree, &after).unwrap();
    assert_eq!(sandbox.git.current_head(&worktree).unwrap(), after);
}

#[test]
fn an_ancestor_the_clone_lacks_is_fetched_though_the_descendant_is_held() {
    let sandbox = Sandbox::new();
    let (worktree, before, after) = pushed_from_another_clone(&sandbox);
    // The clone holds `after`, not what the branch is moved to next.
    assert!(sandbox.git.is_ancestor(&worktree, &before, &after).unwrap());
    let other = sandbox.root.join("other");
    sandbox.run(&other, &["reset", "--quiet", "--hard", &before.0]);
    sandbox.write(&other, "old", "three\n");
    sandbox.run(&other, &["commit", "--quiet", "-am", "third"]);
    sandbox.run(
        &other,
        &["push", "--quiet", "--force", "origin", "fix/thing"],
    );
    let seen = CommitSha(
        sandbox
            .run(&other, &["rev-parse", "HEAD"])
            .trim()
            .to_string(),
    );

    // `seen` is unknown to the clone: it is fetched, and is not an ancestor.
    assert!(!sandbox.git.is_ancestor(&worktree, &seen, &after).unwrap());
}
