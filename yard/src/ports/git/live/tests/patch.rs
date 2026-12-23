//! `commit_patch` on real git: the diagnosis's test committed by itself.

use super::*;
use crate::ports::git::PatchCommit;

const MESSAGE: &str = "Test for t-7: fails until the fix";

fn committed(sandbox: &Sandbox, worktree: &Worktree, patch: &str) -> CommitSha {
    match sandbox.git.commit_patch(worktree, patch, MESSAGE).unwrap() {
        PatchCommit::Committed(commit) => commit,
        other => panic!("expected a commit: {other:?}"),
    }
}

/// A worktree with one commit of `lib.rs`, and a patch that adds a test to
/// it and in a new file. The files hold the patch, uncommitted.
fn with_test() -> (Sandbox, Worktree, String) {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "lib.rs", "fn one() {}\n");
    sandbox.git.commit(&worktree, "t-7: earlier").unwrap();
    sandbox.write(&worktree.path, "lib.rs", "fn one() {}\nfn test_one() {}\n");
    sandbox.write(&worktree.path, "tests/new.rs", "fn test_two() {}\n");
    let patch = sandbox.git.worktree_diff(&worktree).unwrap();
    (sandbox, worktree, patch)
}

fn status(sandbox: &Sandbox, worktree: &Worktree) -> String {
    sandbox.run(
        &worktree.path,
        &["status", "--porcelain", "--untracked-files=all"],
    )
}

/// The patch is committed alone, on top of the branch's commits, and only
/// once, even after the build edited the test.
#[test]
fn a_patch_is_committed_alone_and_once() {
    let (sandbox, worktree, patch) = with_test();
    let before = sandbox.git.current_head(&worktree).unwrap();
    sandbox.write(&worktree.path, "other.rs", "fn other() {}\n");

    let commit = committed(&sandbox, &worktree, &patch);

    let parent = sandbox.run(&worktree.path, &["rev-parse", "HEAD^"]);
    assert_eq!(parent, before.0, "history was rewritten");
    assert_eq!(
        sandbox.run(&worktree.path, &["log", "-1", "--format=%s"]),
        MESSAGE
    );
    let files = ["show", "--format=", "--name-only", commit.0.as_str()];
    assert_eq!(sandbox.run(&worktree.path, &files), "lib.rs\ntests/new.rs");
    assert_eq!(status(&sandbox, &worktree), "?? other.rs");

    let again = sandbox
        .git
        .commit_patch(&worktree, &patch, MESSAGE)
        .unwrap();
    assert_eq!(again, PatchCommit::AlreadyIn);

    sandbox.write(
        &worktree.path,
        "lib.rs",
        "fn one() {}\nfn test_one() { one() }\n",
    );
    sandbox.git.commit(&worktree, "t-7: fix").unwrap();
    let head = sandbox.git.current_head(&worktree).unwrap();
    let edited = sandbox
        .git
        .commit_patch(&worktree, &patch, MESSAGE)
        .unwrap();
    assert_eq!(edited, PatchCommit::AlreadyIn);
    assert_eq!(sandbox.git.current_head(&worktree).unwrap(), head);
}

/// A run that died after the branch moved and before the index did is
/// finished by the next one: the test, changed file and new file alike, is
/// not left staged for reversal, and a file edited since keeps its edit.
#[test]
fn a_commit_cut_short_before_the_index_is_finished_by_the_next_run() {
    let (sandbox, worktree, patch) = with_test();
    let commit = committed(&sandbox, &worktree, &patch);
    sandbox.run(&worktree.path, &["read-tree", "HEAD^"]);
    assert_ne!(status(&sandbox, &worktree), "");

    let again = sandbox.git.commit_patch(&worktree, &patch, MESSAGE);

    assert_eq!(again.unwrap(), PatchCommit::AlreadyIn);
    assert_eq!(status(&sandbox, &worktree), "");
    assert_eq!(sandbox.git.current_head(&worktree).unwrap(), commit);

    sandbox.run(&worktree.path, &["read-tree", "HEAD^"]);
    sandbox.write(&worktree.path, "tests/new.rs", "fn edited() {}\n");
    let again = sandbox.git.commit_patch(&worktree, &patch, MESSAGE);
    assert_eq!(again.unwrap(), PatchCommit::AlreadyIn);
    assert_eq!(status(&sandbox, &worktree), "M tests/new.rs");
    let text = fs::read_to_string(worktree.path.join("tests/new.rs")).unwrap();
    assert_eq!(text, "fn edited() {}\n");
}

/// A worktree made on another host is clean: the commit writes the files.
#[test]
fn a_patch_committed_in_a_clean_worktree_writes_its_files() {
    let (sandbox, worktree, patch) = with_test();
    sandbox.run(&worktree.path, &["checkout", "--quiet", "lib.rs"]);
    fs::remove_file(worktree.path.join("tests/new.rs")).unwrap();

    committed(&sandbox, &worktree, &patch);

    assert_eq!(status(&sandbox, &worktree), "");
    let text = fs::read_to_string(worktree.path.join("tests/new.rs")).unwrap();
    assert_eq!(text, "fn test_two() {}\n");
}

#[test]
fn a_patch_that_does_not_apply_changes_nothing() {
    let (sandbox, worktree, patch) = with_test();
    sandbox.write(&worktree.path, "lib.rs", "fn rewritten() {}\n");
    fs::remove_file(worktree.path.join("tests/new.rs")).unwrap();
    sandbox.git.commit(&worktree, "t-7: rewrite").unwrap();
    let head = sandbox.git.current_head(&worktree).unwrap();

    let made = sandbox
        .git
        .commit_patch(&worktree, &patch, MESSAGE)
        .unwrap();

    let PatchCommit::DoesNotApply(why) = made else {
        panic!("expected a refusal: {made:?}");
    };
    assert!(why.contains("lib.rs"), "{why}");
    assert_eq!(sandbox.git.current_head(&worktree).unwrap(), head);
    assert_eq!(status(&sandbox, &worktree), "");
}

/// Fiber's bug check takes the first commit after the merge base. After two
/// merges of main that is still the test, without the fix.
#[test]
fn the_test_stays_first_after_main_is_merged_in_twice() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "test.rs", "fn test_one() {}\n");
    let patch = sandbox.git.worktree_diff(&worktree).unwrap();
    let test = committed(&sandbox, &worktree, &patch);
    sandbox.write(&worktree.path, "fix.rs", "fn fix() {}\n");
    sandbox.git.commit(&worktree, "t-7: fix").unwrap();
    for (name, file) in [("first", "a.rs"), ("second", "b.rs")] {
        sandbox.push_to_main(name, file, "fn main_moved() {}\n");
        let merged = sandbox.git.merge_main(&worktree).unwrap();
        assert!(matches!(merged, MergeMain::Merged(_)), "{merged:?}");
    }

    let base = sandbox.run(&worktree.path, &["merge-base", "origin/main", "HEAD"]);
    let range = format!("{base}..HEAD");
    let args = [
        "rev-list",
        "--reverse",
        "--first-parent",
        "--no-merges",
        &range,
    ];
    let commits = sandbox.run(&worktree.path, &args);
    assert_eq!(commits.lines().next(), Some(test.0.as_str()), "{commits}");
    assert_eq!(commits.lines().count(), 2, "{commits}");
}
