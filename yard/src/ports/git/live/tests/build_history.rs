//! A deployed build must be on readable main before its history is trusted.

use super::*;

#[test]
fn build_history_contains_ancestors_and_refuses_unknown_or_off_main() {
    let sandbox = Sandbox::new();
    let clone = sandbox.git.clones.join(REPO);
    let tree = Worktree {
        path: clone.clone(),
        branch: "main".into(),
    };
    let first = sandbox.run(&clone, &["rev-parse", "HEAD"]);
    sandbox.push_to_main("other", "second", "second\n");
    sandbox.run(&clone, &["fetch", "--quiet", "origin"]);
    let second = sandbox.run(&clone, &["rev-parse", "origin/main"]);
    let history = sandbox
        .git
        .build_history(&tree, &CommitSha(second[..12].into()))
        .unwrap();
    assert_eq!(history, vec![CommitSha(second), CommitSha(first)]);
    assert!(
        sandbox
            .git
            .build_history(&tree, &CommitSha("ffffffffffff".into()))
            .is_err()
    );
    sandbox.run(
        &clone,
        &["commit", "--quiet", "--allow-empty", "-m", "off main"],
    );
    let off_main = sandbox.run(&clone, &["rev-parse", "HEAD"]);
    assert!(
        sandbox
            .git
            .build_history(&tree, &CommitSha(off_main))
            .is_err()
    );
}
