//! The job's own commits after its merge of main (t-802, D-802-1).

use super::*;

/// A conflicted merge of main into the branch, committed as `resolved`
/// holds `file`: the worktree and the merge commit.
fn merged_conflict(sandbox: &Sandbox, file: &str, resolved: &str) -> (Worktree, CommitSha) {
    sandbox.push_to_main("base", file, "base\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, file, "mine\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.push_to_main("other", file, "theirs\n");
    let MergeMain::Conflict { .. } = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("expected a conflict");
    };
    sandbox.write(&worktree.path, file, resolved);
    let merge = sandbox.git.commit(&worktree, "t-7: merge main").unwrap();
    (worktree, merge)
}

#[test]
fn a_follow_up_names_its_files_as_stored_and_its_commits_oldest_first() {
    let sandbox = Sandbox::new();
    let (worktree, merge) = merged_conflict(&sandbox, "README", "mine\ntheirs\n");
    // Paths git quotes without `-z`: a non-ASCII one and one with a tab.
    let accented = "docs/caf\u{e9}.md";
    let tabbed = "docs/a\tb.md";
    sandbox.write(&worktree.path, accented, "one\ntwo\n");
    let first = sandbox.git.commit(&worktree, "t-7: one").unwrap();
    sandbox.write(&worktree.path, tabbed, "one\n");
    let second = sandbox.git.commit(&worktree, "t-7: two").unwrap();

    let shown = sandbox.git.follow_up(&worktree, &merge, &second).unwrap();

    let file = |path: &str, added| Remerged {
        path: path.to_string(),
        conflicted: false,
        added,
        removed: 0,
    };
    assert_eq!(shown.files, [file(tabbed, 1), file(accented, 2)]);
    assert_eq!(shown.commits, [first, second]);
}

#[test]
fn a_leftover_separator_is_a_marker_with_a_commit_after_the_merge_too() {
    let sandbox = Sandbox::new();
    let (worktree, merge) = merged_conflict(&sandbox, "notes.md", "mine\n=======\ntheirs\n");
    let paths = ["notes.md".to_string()];
    assert_eq!(
        sandbox.git.conflict_markers(&worktree, &paths).unwrap(),
        ["notes.md"]
    );

    sandbox.write(&worktree.path, "format.txt", "formatted\n");
    let follow = sandbox.git.commit(&worktree, "t-7: format").unwrap();
    assert_eq!(sandbox.git.parents(&worktree, &follow).unwrap(), [merge]);

    assert_eq!(
        sandbox.git.conflict_markers(&worktree, &paths).unwrap(),
        ["notes.md"]
    );
}

#[test]
fn a_configured_external_diff_does_not_blank_the_follow_up_patch() {
    let sandbox = Sandbox::new();
    let (worktree, merge) = merged_conflict(&sandbox, "README", "mine\ntheirs\n");
    // An external diff that prints nothing, and color forced on.
    for (key, value) in [("diff.external", "/usr/bin/true"), ("color.diff", "always")] {
        let set = std::process::Command::new("git")
            .current_dir(&worktree.path)
            .args(["config", key, value])
            .status()
            .unwrap();
        assert!(set.success());
    }
    sandbox.write(&worktree.path, "format.txt", "formatted\n");
    let follow = sandbox.git.commit(&worktree, "t-7: format").unwrap();

    let shown = sandbox.git.follow_up(&worktree, &merge, &follow).unwrap();

    assert!(shown.diff.contains("+formatted"), "{}", shown.diff);
    assert!(!shown.diff.contains('\u{1b}'), "{}", shown.diff);
}
