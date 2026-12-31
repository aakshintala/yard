//! Worktrees on remote branches, reuse, commits, reroots, saves, bundles and pushes.

use super::*;

#[test]
fn corrupt_index_is_saved_and_rebuilt_without_losing_work() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "README", "unsaved edit\n");
    sandbox.write(&worktree.path, "new-file", "new work\n");
    let index = PathBuf::from(sandbox.run(
        &worktree.path,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
    ));
    let mut truncated = fs::read(&index).unwrap();
    truncated.truncate(truncated.len() / 2);
    fs::write(&index, &truncated).unwrap();

    assert_eq!(
        sandbox
            .git
            .locate(REPO, TICKET, &worktree, None, &Start::Wip)
            .unwrap(),
        Located::Here
    );
    assert_eq!(
        fs::read(index.with_file_name("index.yard-corrupt-0")).unwrap(),
        truncated
    );
    assert_eq!(
        fs::read_to_string(worktree.path.join("README")).unwrap(),
        "unsaved edit\n"
    );
    assert_eq!(
        fs::read_to_string(worktree.path.join("new-file")).unwrap(),
        "new work\n"
    );
    sandbox.run(&worktree.path, &["fetch", "--quiet", "origin"]);
    sandbox.git.commit(&worktree, "keep edits").unwrap();
}

#[test]
fn readable_index_is_kept_and_failed_rebuild_names_worktree() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "README", "staged\n");
    sandbox.run(&worktree.path, &["add", "README"]);
    let index = PathBuf::from(sandbox.run(
        &worktree.path,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
    ));
    let before = fs::read(&index).unwrap();
    sandbox.git.worktree(REPO, TICKET).unwrap();
    assert_eq!(fs::read(&index).unwrap(), before);
    assert!(!index.with_file_name("index.yard-corrupt-0").exists());
    assert_eq!(
        sandbox.run(&worktree.path, &["diff", "--cached", "--name-only"]),
        "README"
    );

    fs::write(&index, b"broken").unwrap();
    sandbox.run(
        &worktree.path,
        &["symbolic-ref", "HEAD", "refs/heads/missing"],
    );
    let error = sandbox.git.worktree(REPO, TICKET).unwrap_err().to_string();
    assert!(
        error.contains(&worktree.path.display().to_string()),
        "{error}"
    );
    assert_eq!(fs::read(&index).unwrap(), b"broken");
    assert_eq!(
        fs::read(index.with_file_name("index.yard-corrupt-0")).unwrap(),
        b"broken"
    );
    assert_eq!(
        fs::read_to_string(worktree.path.join("README")).unwrap(),
        "staged\n"
    );
}

#[test]
fn a_remote_branch_deleted_after_the_claim_fails_the_push_and_is_not_recreated() {
    let sandbox = Sandbox::new();
    let other = sandbox.checkout("other");
    sandbox.run(&other, &["checkout", "--quiet", "-b", "fix/thing"]);
    sandbox.write(&other, "old", "work\n");
    sandbox.run(&other, &["add", "old"]);
    sandbox.run(&other, &["commit", "--quiet", "-m", "old work"]);
    sandbox.run(&other, &["push", "--quiet", "origin", "fix/thing"]);
    let worktree = sandbox
        .git
        .worktree_on(REPO, TICKET, "fix/thing")
        .unwrap()
        .unwrap();

    // Someone deletes the branch between the claim and the first push.
    sandbox.run(
        &other,
        &["push", "--quiet", "origin", "--delete", "fix/thing"],
    );
    sandbox.write(&worktree.path, "new", "more\n");
    sandbox.git.commit(&worktree, "t-7: more").unwrap();

    let error = sandbox.git.push(&worktree, None).unwrap_err();
    assert!(
        matches!(&error, PortError::BranchMissing { message, .. } if message.contains("fix/thing")),
        "{error:?}"
    );
    let remote = sandbox.root.join("remote.git");
    for branch in ["fix/thing", "yard/t-7"] {
        assert!(!sandbox.git.exists(&remote, branch).unwrap(), "{branch}");
    }
}

#[test]
fn a_worktree_on_a_remote_branch_takes_commits_pushed_to_it_since() {
    let sandbox = Sandbox::new();
    let other = sandbox.checkout("other");
    sandbox.run(&other, &["checkout", "--quiet", "-b", "fix/thing"]);
    sandbox.write(&other, "old", "work\n");
    sandbox.run(&other, &["add", "old"]);
    sandbox.run(&other, &["commit", "--quiet", "-m", "old work"]);
    sandbox.run(&other, &["push", "--quiet", "origin", "fix/thing"]);
    let worktree = sandbox
        .git
        .worktree_on(REPO, TICKET, "fix/thing")
        .unwrap()
        .unwrap();

    // Someone repairs the branch on the remote; the ticket has no commit
    // of its own, as after a claim that parked on a conflict.
    sandbox.write(&other, "repair", "fixed\n");
    sandbox.run(&other, &["add", "repair"]);
    sandbox.run(&other, &["commit", "--quiet", "-m", "repair"]);
    sandbox.run(&other, &["push", "--quiet", "origin", "fix/thing"]);
    assert_eq!(
        sandbox.git.worktree_on(REPO, TICKET, "fix/thing").unwrap(),
        Some(worktree.clone())
    );
    assert_eq!(
        sandbox.run(&worktree.path, &["rev-parse", "HEAD"]),
        sandbox.remote_head("fix/thing")
    );

    // The same with the worktree gone.
    sandbox.write(&other, "again", "more\n");
    sandbox.run(&other, &["add", "again"]);
    sandbox.run(&other, &["commit", "--quiet", "-m", "again"]);
    sandbox.run(&other, &["push", "--quiet", "origin", "fix/thing"]);
    fs::remove_dir_all(&worktree.path).unwrap();
    let back = sandbox
        .git
        .worktree_on(REPO, TICKET, "fix/thing")
        .unwrap()
        .unwrap();
    assert_eq!(
        sandbox.run(&back.path, &["rev-parse", "HEAD"]),
        sandbox.remote_head("fix/thing")
    );

    // Commits of the ticket's own are kept, not overwritten.
    sandbox.write(&back.path, "mine", "x\n");
    let mine = sandbox.git.commit(&back, "t-7: mine").unwrap();
    sandbox.write(&other, "theirs", "y\n");
    sandbox.run(&other, &["add", "theirs"]);
    sandbox.run(&other, &["commit", "--quiet", "-m", "theirs"]);
    sandbox.run(&other, &["push", "--quiet", "origin", "fix/thing"]);
    sandbox.git.worktree_on(REPO, TICKET, "fix/thing").unwrap();
    assert_eq!(sandbox.git.head(&back.path).unwrap(), mine);
}

#[test]
fn a_remote_branch_deleted_after_a_fetch_is_gone_even_with_a_local_worktree() {
    let sandbox = Sandbox::new();
    let other = sandbox.checkout("other");
    sandbox.run(&other, &["checkout", "--quiet", "-b", "fix/thing"]);
    sandbox.write(&other, "old", "work\n");
    sandbox.run(&other, &["add", "old"]);
    sandbox.run(&other, &["commit", "--quiet", "-m", "old work"]);
    sandbox.run(&other, &["push", "--quiet", "origin", "fix/thing"]);
    // The first call fetches the branch and leaves a worktree behind.
    assert!(
        sandbox
            .git
            .worktree_on(REPO, TICKET, "fix/thing")
            .unwrap()
            .is_some()
    );
    sandbox.run(
        &other,
        &["push", "--quiet", "origin", "--delete", "fix/thing"],
    );
    // The stale tracking ref and the local worktree must not hide it.
    assert_eq!(
        sandbox.git.worktree_on(REPO, TICKET, "fix/thing").unwrap(),
        None
    );
    // Nor a stale tracking ref with no local branch yet.
    let second = TicketId(8);
    sandbox.run(&other, &["push", "--quiet", "origin", "fix/thing"]);
    sandbox.run(
        &sandbox.git.clones.join(REPO),
        &["fetch", "--quiet", "origin"],
    );
    sandbox.run(
        &other,
        &["push", "--quiet", "origin", "--delete", "fix/thing"],
    );
    assert_eq!(
        sandbox.git.worktree_on(REPO, second, "fix/thing").unwrap(),
        None
    );
}

#[test]
fn the_credential_helper_is_given_its_config_and_is_set_again_on_a_reused_worktree() {
    let mut sandbox = Sandbox::new();
    sandbox.git.credential_config = Some(PathBuf::from("/etc/it's/yard.toml"));
    sandbox.git.yard = Some(PathBuf::from("/opt/yard bin/yard"));
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    // The worktree's own settings, beside yard's global file's.
    let get = |key: &str| {
        sandbox.run(
            &worktree.path,
            &["config", "--worktree", "-z", "--get-all", key],
        )
    };
    let helper = "credential.https://github.com.helper";
    let path = "credential.https://github.com.usehttppath";
    let expected = "\0!'/opt/yard bin/yard' --config '/etc/it'\\''s/yard.toml' credential\0";
    assert_eq!(get(helper), expected);

    // A worktree made before the settings existed, or cut short after
    // `worktree add`: no settings, and a helper from elsewhere.
    for key in [helper, path] {
        sandbox.run(
            &worktree.path,
            &["config", "--worktree", "--unset-all", key],
        );
    }
    sandbox.run(
        &worktree.path,
        &["config", "--worktree", "--add", helper, "store"],
    );
    sandbox.git.worktree(REPO, TICKET).unwrap();
    assert_eq!(get(helper), expected);
    assert_eq!(get(path), "true\0");
    // Again: no helper twice.
    sandbox.git.worktree(REPO, TICKET).unwrap();
    assert_eq!(get(helper), expected);
}

#[test]
fn the_worktree_is_reused_and_keeps_its_commits() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "work", "one\n");
    let commit = sandbox.git.commit(&worktree, "t-7: work").unwrap();

    assert_eq!(sandbox.git.worktree(REPO, TICKET).unwrap(), worktree);
    assert_eq!(sandbox.git.head(&worktree.path).unwrap(), commit);
}

#[test]
fn the_current_head_is_a_commit_made_before_this_call() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let start = Git::current_head(&sandbox.git, &worktree).unwrap();
    sandbox.write(&worktree.path, "work", "one\n");
    let commit = sandbox.git.commit(&worktree, "t-7: work").unwrap();

    // Nothing left to commit, as after a crash: HEAD still names the commit.
    assert!(!sandbox.git.changed(&worktree).unwrap());
    assert_eq!(Git::current_head(&sandbox.git, &worktree).unwrap(), commit);
    assert_ne!(start, commit);
}

#[test]
fn a_worktree_lost_in_a_crash_comes_back_with_its_branch() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "work", "one\n");
    let commit = sandbox.git.commit(&worktree, "t-7: work").unwrap();
    fs::remove_dir_all(&worktree.path).unwrap();

    assert_eq!(sandbox.git.worktree(REPO, TICKET).unwrap(), worktree);
    assert_eq!(sandbox.git.head(&worktree.path).unwrap(), commit);
    assert!(worktree.path.join("work").exists());
}

#[test]
fn a_worktree_on_another_branch_is_refused() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.run(&worktree.path, &["switch", "--quiet", "-c", "elsewhere"]);
    let error = message(sandbox.git.worktree(REPO, TICKET).unwrap_err());
    assert!(
        error.contains("is on `elsewhere`, not `yard/t-7`"),
        "{error}"
    );
}

#[test]
fn a_repo_that_could_leave_the_root_is_refused() {
    let sandbox = Sandbox::new();
    for repo in ["../escape", "example/..", "widgets", "a/b/c", "/abs/olute"] {
        let error = message(sandbox.git.worktree(repo, TICKET).unwrap_err());
        assert!(error.contains("is not a repo"), "{repo}: {error}");
    }
}

#[test]
fn nothing_to_commit_is_an_error_not_an_empty_commit() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let before = sandbox.git.head(&worktree.path).unwrap();
    assert!(!sandbox.git.changed(&worktree).unwrap());
    let error = message(sandbox.git.commit(&worktree, "t-7: nothing").unwrap_err());
    assert!(
        error.starts_with(&format!("git: {NOTHING_TO_COMMIT}")),
        "{error}"
    );
    assert_eq!(sandbox.git.head(&worktree.path).unwrap(), before);
}

#[test]
fn commit_takes_new_changed_and_deleted_files() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let path = &worktree.path;
    fs::remove_file(path.join("README")).unwrap();
    fs::create_dir(path.join("src")).unwrap();
    sandbox.write(path, "src/new", "new\n");
    assert!(sandbox.git.changed(&worktree).unwrap());
    let commit = sandbox.git.commit(&worktree, "t-7: work").unwrap();
    assert!(!sandbox.git.changed(&worktree).unwrap());
    assert_eq!(sandbox.run(path, &["status", "--porcelain"]), "");
    let changed = sandbox.run(path, &["show", "--name-status", "--format=", &commit.0]);
    assert_eq!(changed, "D\tREADME\nA\tsrc/new");
    assert_eq!(
        sandbox.run(path, &["log", "-1", "--format=%s"]),
        "t-7: work"
    );
}

/// A worktree recorded on another host, outside this one's roots.
pub(super) fn elsewhere() -> Worktree {
    Worktree {
        path: PathBuf::from("/nowhere/yard/worktrees/example/widgets/t-7"),
        branch: "yard/t-7".to_string(),
    }
}

/// The ticket's worktree with one commit pushed to its branch, then lost
/// with its local branch, as on a host that never had it. Returns the
/// pushed commit.
fn pushed_and_lost(sandbox: &Sandbox) -> String {
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "work", "one\n");
    let commit = sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    let clone = sandbox.git.clones.join(REPO);
    let path = worktree.path.to_str().unwrap();
    sandbox.run(&clone, &["worktree", "remove", "--force", path]);
    sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
    commit.0
}

#[test]
fn a_worktree_where_it_was_recorded_is_located_here() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let located = sandbox
        .git
        .locate(REPO, TICKET, &worktree, None, &Start::Wip)
        .unwrap();
    assert_eq!(located, Located::Here);
}

#[test]
fn reroot_at_current_main_ignores_a_stale_main_ref() {
    let sandbox = Sandbox::new();
    let other = sandbox.checkout("other");
    sandbox.write(&other, "deep/main-only", "main\n");
    sandbox.run(&other, &["add", "deep/main-only"]);
    sandbox.run(&other, &["commit", "--quiet", "-m", "main moves"]);
    sandbox.run(&other, &["push", "--quiet", "origin", "main"]);
    sandbox.run(
        &other,
        &["push", "--quiet", "origin", "HEAD:refs/heads/yard/t-7"],
    );
    let Located::Rerooted { worktree, .. } = sandbox
        .git
        .locate(REPO, TICKET, &elsewhere(), None, &Start::Branch)
        .unwrap()
    else {
        panic!("expected reroot");
    };
    assert_eq!(
        sandbox.git.changed_paths(&worktree).unwrap(),
        Vec::<String>::new()
    );
}

#[test]
fn reroot_keeps_branch_deep_paths_after_refreshing_main() {
    let sandbox = Sandbox::new();
    let other = sandbox.checkout("other");
    sandbox.write(&other, "deep/main-only", "main\n");
    sandbox.run(&other, &["add", "deep/main-only"]);
    sandbox.run(&other, &["commit", "--quiet", "-m", "main moves"]);
    sandbox.run(&other, &["push", "--quiet", "origin", "main"]);
    sandbox.write(&other, "deep/branch-only", "branch\n");
    sandbox.run(&other, &["add", "deep/branch-only"]);
    sandbox.run(&other, &["commit", "--quiet", "-m", "branch work"]);
    sandbox.run(
        &other,
        &["push", "--quiet", "origin", "HEAD:refs/heads/yard/t-7"],
    );
    let Located::Rerooted { worktree, .. } = sandbox
        .git
        .locate(REPO, TICKET, &elsewhere(), None, &Start::Branch)
        .unwrap()
    else {
        panic!("expected reroot");
    };
    assert_eq!(
        sandbox.git.changed_paths(&worktree).unwrap(),
        ["deep/branch-only"]
    );
}

#[test]
fn changed_paths_fails_if_main_cannot_be_refreshed() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let missing = sandbox.root.join("missing-remote");
    sandbox.run(
        &worktree.path,
        &["remote", "set-url", "origin", missing.to_str().unwrap()],
    );
    let error = sandbox
        .git
        .changed_paths(&worktree)
        .unwrap_err()
        .to_string();
    assert!(error.contains("fetch"), "{error}");
}

#[test]
fn a_worktree_recorded_outside_the_roots_is_rerooted_from_its_pushed_branch() {
    let sandbox = Sandbox::new();
    let commit = pushed_and_lost(&sandbox);
    let located = sandbox
        .git
        .locate(REPO, TICKET, &elsewhere(), None, &Start::Wip)
        .unwrap();
    let Located::Rerooted {
        worktree,
        commit: head,
    } = located
    else {
        panic!("{located:?}")
    };
    assert_eq!(
        worktree.path,
        sandbox.git.worktrees.join("example/widgets/t-7")
    );
    assert_eq!(head.0, commit);
    assert!(worktree.path.join("work").exists());
    assert_eq!(
        sandbox.run(&worktree.path, &["symbolic-ref", "--short", "HEAD"]),
        "yard/t-7"
    );
    // A second call finds the worktree the first one made.
    let again = sandbox
        .git
        .locate(REPO, TICKET, &elsewhere(), None, &Start::Wip)
        .unwrap();
    assert!(matches!(again, Located::Rerooted { .. }), "{again:?}");
    assert_eq!(
        sandbox
            .git
            .locate(REPO, TICKET, &worktree, None, &Start::Wip)
            .unwrap(),
        Located::Here
    );
}

#[test]
fn a_move_from_the_branch_drops_the_local_commits_a_surviving_branch_holds() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    let clone = sandbox.git.clones.join(REPO);
    let pushed = sandbox.run(&clone, &["rev-parse", "refs/heads/yard/t-7"]);
    // A commit never pushed: the local branch keeps it past the removal.
    sandbox.write(&worktree.path, "local", "only here\n");
    sandbox.git.commit(&worktree, "t-7: local").unwrap();
    sandbox.git.remove_worktree(REPO, TICKET).unwrap();
    let located = sandbox
        .git
        .locate(REPO, TICKET, &elsewhere(), None, &Start::Branch)
        .unwrap();
    let Located::Rerooted { commit, worktree } = located else {
        panic!("{located:?}")
    };
    assert_eq!(commit.0, pushed.trim());
    assert!(!worktree.path.join("local").exists());
}

#[test]
fn a_move_to_a_recorded_save_starts_there_not_at_a_newer_wip_ref_or_surviving_commits() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let wip = "HEAD:refs/yard/wip/yard/t-7";
    sandbox.write(&worktree.path, "one", "job 1\n");
    let first = sandbox.git.commit(&worktree, "t-7: one").unwrap();
    sandbox.run(&worktree.path, &["push", "--quiet", "origin", wip]);
    // Job 2's save reached the remote but the record never saw it.
    sandbox.write(&worktree.path, "two", "job 2\n");
    sandbox.git.commit(&worktree, "t-7: two").unwrap();
    sandbox.run(
        &worktree.path,
        &["push", "--quiet", "--force", "origin", wip],
    );
    sandbox.git.remove_worktree(REPO, TICKET).unwrap();
    // The local branch survives, past the saved commit, as after a stay.
    let clone = sandbox.git.clones.join(REPO);
    let local = sandbox.run(&clone, &["rev-parse", "refs/heads/yard/t-7"]);
    assert_ne!(local.trim(), first.0);

    let located = sandbox
        .git
        .locate(
            REPO,
            TICKET,
            &elsewhere(),
            None,
            &Start::Commit(first.clone()),
        )
        .unwrap();
    let Located::Rerooted { commit, worktree } = located else {
        panic!("{located:?}")
    };
    assert_eq!(commit, first);
    assert!(worktree.path.join("one").exists());
    assert!(!worktree.path.join("two").exists());
    let local = sandbox.run(&clone, &["rev-parse", "refs/heads/yard/t-7"]);
    assert_eq!(local.trim(), first.0);
}

#[test]
fn a_move_that_gave_everything_up_drops_a_surviving_local_branch_when_nothing_is_pushed() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "lost", "never saved\n");
    sandbox.git.commit(&worktree, "t-7: lost").unwrap();
    sandbox.git.remove_worktree(REPO, TICKET).unwrap();
    let clone = sandbox.git.clones.join(REPO);

    let located = sandbox
        .git
        .locate(REPO, TICKET, &elsewhere(), None, &Start::Base)
        .unwrap();
    assert_eq!(located, Located::Missing);
    let local = sandbox.run(&clone, &["branch", "--list", "yard/t-7"]);
    assert!(local.trim().is_empty(), "{local}");
    // The caller's fresh worktree starts from the base.
    let fresh = sandbox.git.worktree(REPO, TICKET).unwrap();
    assert!(!fresh.path.join("lost").exists());
}

#[test]
fn a_fresh_worktree_after_a_move_that_gave_everything_up_ignores_the_wip_ref() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let base = sandbox.git.current_head(&worktree).unwrap();
    sandbox.write(&worktree.path, "given_up", "saved, but no wip.saved\n");
    sandbox.git.commit(&worktree, "t-7: given up").unwrap();
    // A save that moved the wip ref but was never recorded.
    let wip = "HEAD:refs/yard/wip/yard/t-7";
    sandbox.run(&worktree.path, &["push", "--quiet", "origin", wip]);
    sandbox.write(&worktree.path, "loose", "uncommitted\n");
    sandbox.git.save_wip(&worktree).unwrap();
    sandbox.git.remove_worktree(REPO, TICKET).unwrap();

    let located = sandbox
        .git
        .locate(REPO, TICKET, &elsewhere(), None, &Start::Base)
        .unwrap();
    assert_eq!(located, Located::Missing);
    let fresh = sandbox.git.fresh_worktree(REPO, TICKET).unwrap();
    assert_eq!(sandbox.git.current_head(&fresh).unwrap(), base);
    assert!(!fresh.path.join("given_up").exists());
    assert!(!fresh.path.join("loose").exists());
    assert!(!sandbox.git.changed(&fresh).unwrap());
}

#[test]
fn a_rerooted_worktree_starts_from_the_saved_head_only_when_it_descends_from_the_branch() {
    let sandbox = Sandbox::new();
    // Saved work on top of the pushed branch: the saved head wins.
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    sandbox.write(&worktree.path, "saved", "two\n");
    let saved = sandbox.git.commit(&worktree, "t-7: saved").unwrap();
    let wip = "HEAD:refs/yard/wip/yard/t-7";
    sandbox.run(&worktree.path, &["push", "--quiet", "origin", wip]);
    let clone = sandbox.git.clones.join(REPO);
    let path = worktree.path.to_str().unwrap().to_string();
    sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
    sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
    let located = sandbox
        .git
        .locate(REPO, TICKET, &elsewhere(), None, &Start::Wip)
        .unwrap();
    let Located::Rerooted { commit, .. } = located else {
        panic!("{located:?}")
    };
    assert_eq!(commit, saved);

    // A move gave the saved work up (`--from-branch`): the pushed
    // branch's head, though the saved head descends from it.
    let pushed = sandbox.run(&clone, &["rev-parse", "refs/remotes/origin/yard/t-7"]);
    sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
    sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
    let located = sandbox
        .git
        .locate(REPO, TICKET, &elsewhere(), None, &Start::Branch)
        .unwrap();
    let Located::Rerooted { commit, .. } = located else {
        panic!("{located:?}")
    };
    assert_eq!(commit.0, pushed.trim());

    // The branch moved past the saved head on another path: the branch
    // wins, however recent the saved commit.
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "saved", "two\n");
    sandbox.git.commit(&worktree, "t-7: saved").unwrap();
    sandbox.run(&worktree.path, &["push", "--quiet", "origin", wip]);
    sandbox.run(&worktree.path, &["reset", "--quiet", "--hard", "HEAD^"]);
    sandbox.write(&worktree.path, "pushed", "three\n");
    let pushed = sandbox.git.commit(&worktree, "t-7: pushed").unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    let clone = sandbox.git.clones.join(REPO);
    let path = worktree.path.to_str().unwrap().to_string();
    sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
    sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
    let located = sandbox
        .git
        .locate(REPO, TICKET, &elsewhere(), None, &Start::Wip)
        .unwrap();
    let Located::Rerooted { commit, .. } = located else {
        panic!("{located:?}")
    };
    assert_eq!(commit, pushed);
}

#[test]
fn the_branch_work_shows_its_commits_and_new_files() {
    let sandbox = Sandbox::new();
    let (worktree, _) = dirty(&sandbox);
    let text = Git::uncommitted(&sandbox.git, &worktree).unwrap();
    // The commit, the change to a tracked file and the new file's text.
    assert!(text.contains("+one"), "{text}");
    assert!(text.contains("+changed"), "{text}");
    assert!(text.contains("new file untracked:\ntwo"), "{text}");
    assert!(!text.contains("ignored"), "{text}");
    // A clean worktree with a commit is not `Nothing`.
    let clean = sandbox.git.worktree(REPO, TicketId(8)).unwrap();
    sandbox.write(&clean.path, "kept", "kept\n");
    sandbox.git.commit(&clean, "t-8: work").unwrap();
    assert!(
        Git::uncommitted(&sandbox.git, &clean)
            .unwrap()
            .contains("+kept")
    );
}

#[test]
fn a_rerooted_worktree_gets_saved_uncommitted_work_back_as_changes() {
    let sandbox = Sandbox::new();
    let (worktree, commit) = dirty(&sandbox);
    sandbox.git.push(&worktree, None).unwrap();
    sandbox.git.save_wip(&worktree).unwrap();
    let clone = sandbox.git.clones.join(REPO);
    let path = worktree.path.to_str().unwrap().to_string();
    sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
    sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
    let located = sandbox
        .git
        .locate(REPO, TICKET, &elsewhere(), None, &Start::Wip)
        .unwrap();
    let Located::Rerooted {
        worktree,
        commit: head,
    } = located
    else {
        panic!("{located:?}")
    };
    // The real head, not the save commit, clean until a job's start
    // lays the save over it.
    assert_eq!(head, commit);
    assert_eq!(sandbox.git.head(&worktree.path).unwrap(), commit);
    assert!(!sandbox.git.changed(&worktree).unwrap());
    let save = sandbox.git.restore_saved(&worktree).unwrap();
    assert!(save.is_some());
    assert_eq!(sandbox.git.head(&worktree.path).unwrap(), commit);
    let mut paths = sandbox.git.uncommitted(&worktree.path).unwrap();
    paths.sort();
    assert_eq!(paths, ["README", "staged", "untracked"]);
    assert_eq!(
        fs::read_to_string(worktree.path.join("untracked")).unwrap(),
        "two\n"
    );
    assert!(!super::super::restoring(&worktree.path).exists());
}

#[test]
fn a_worktree_still_at_an_old_root_of_the_same_clone_is_rerooted_not_refused() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "work", "one\n");
    let commit = sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    // The worktree stays registered and on disk, at a root this runner
    // no longer has.
    let clone = sandbox.git.clones.join(REPO);
    let old = sandbox.root.join("old-root/t-7");
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    let from = worktree.path.to_str().unwrap().to_string();
    sandbox.run(&clone, &["worktree", "move", &from, old.to_str().unwrap()]);
    let recorded = Worktree {
        path: old.clone(),
        branch: "yard/t-7".to_string(),
    };
    let located = sandbox
        .git
        .locate(REPO, TICKET, &recorded, None, &Start::Wip)
        .unwrap();
    let Located::Rerooted {
        worktree,
        commit: head,
    } = located
    else {
        panic!("{located:?}")
    };
    assert_eq!(head, commit);
    assert_eq!(
        worktree.path,
        sandbox.git.worktrees.join("example/widgets/t-7")
    );
    assert!(worktree.path.join("work").exists());
    assert!(old.exists());
}

#[test]
fn a_worktree_recorded_elsewhere_with_nothing_pushed_is_missing() {
    let sandbox = Sandbox::new();
    let located = sandbox
        .git
        .locate(REPO, TICKET, &elsewhere(), None, &Start::Wip)
        .unwrap();
    assert_eq!(located, Located::Missing);
    assert!(!sandbox.git.worktrees.join("example/widgets/t-7").exists());
}

#[test]
fn the_state_is_the_head_and_the_uncommitted_paths_and_none_without_a_worktree() {
    let sandbox = Sandbox::new();
    assert_eq!(sandbox.git.state(REPO, TICKET).unwrap(), None);
    let (_, commit) = dirty(&sandbox);
    let state = sandbox.git.state(REPO, TICKET).unwrap().unwrap();
    assert_eq!(state.head, commit);
    let mut paths = state.uncommitted;
    paths.sort();
    assert_eq!(paths, ["README", "staged", "untracked"]);
}

#[test]
fn close_skips_empty_work_and_saves_work_behind_main_workflows() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let remote = sandbox.root.join("remote.git");
    assert!(
        sandbox
            .git
            .closed_workflows(REPO, TICKET)
            .unwrap()
            .is_none()
    );
    assert!(sandbox.git.save_closed(REPO, TICKET).unwrap().is_none());
    sandbox.push_to_main("other", ".github/workflows/ci.yml", "main workflow\n");
    assert!(
        sandbox
            .git
            .closed_workflows(REPO, TICKET)
            .unwrap()
            .is_none()
    );
    assert!(sandbox.git.save_closed(REPO, TICKET).unwrap().is_none());
    assert!(
        sandbox
            .git
            .bundle_with(
                REPO,
                TICKET,
                crate::ports::git::live::bundle::Outgoing::Closed,
                false,
                false
            )
            .unwrap()
            .is_none()
    );
    assert!(
        !sandbox
            .git
            .run(&remote, &["rev-parse", "--verify", "refs/yard/closed/t-7"])
            .unwrap()
            .success
    );

    let head = sandbox.git.current_head(&worktree).unwrap();
    sandbox.write(&worktree.path, "untracked", "own work\n");
    let compared = sandbox.git.closed_workflows(REPO, TICKET).unwrap().unwrap();
    assert!(compared.files.iter().all(|file| file.head == file.base));
    let bundled = sandbox
        .git
        .bundle_with(
            REPO,
            TICKET,
            crate::ports::git::live::bundle::Outgoing::Closed,
            false,
            false,
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        sandbox.run(
            &worktree.path,
            &[
                "show",
                &format!("{}:.github/workflows/ci.yml", bundled.commit.0)
            ]
        ),
        "main workflow"
    );
    assert_eq!(
        sandbox.run(
            &worktree.path,
            &["show", &format!("{}:untracked", bundled.commit.0)]
        ),
        "own work"
    );
    let saved = sandbox.git.save_closed(REPO, TICKET).unwrap().unwrap();
    assert_eq!(
        sandbox.run(&remote, &["show", &format!("{}:untracked", saved.0)]),
        "own work"
    );
    assert_eq!(
        sandbox.run(
            &remote,
            &["show", &format!("{}:.github/workflows/ci.yml", saved.0)]
        ),
        "main workflow"
    );
    assert_eq!(sandbox.git.current_head(&worktree).unwrap(), head);
    assert!(!worktree.path.join(".github/workflows/ci.yml").exists());

    sandbox.write(
        &worktree.path,
        ".github/workflows/ci.yml",
        "ticket workflow\n",
    );
    let compared = sandbox.git.closed_workflows(REPO, TICKET).unwrap().unwrap();
    let workflow = compared
        .files
        .iter()
        .find(|file| file.path == ".github/workflows/ci.yml")
        .unwrap();
    assert_eq!(workflow.head.as_deref(), Some("ticket workflow\n"));
    assert_eq!(workflow.base, None);
}

#[test]
fn a_closed_tickets_work_is_saved_to_its_ref_without_moving_anything() {
    let sandbox = Sandbox::new();
    assert_eq!(sandbox.git.save_closed(REPO, TICKET).unwrap(), None);
    let (worktree, commit) = dirty(&sandbox);
    let index =
        |sandbox: &Sandbox| sandbox.run(&worktree.path, &["diff", "--cached", "--name-only"]);
    let before = (
        index(&sandbox),
        sandbox.run(&worktree.path, &["status", "--porcelain"]),
    );
    let saved = sandbox.git.save_closed(REPO, TICKET).unwrap().unwrap();
    let remote = sandbox.root.join("remote.git");
    assert_eq!(
        sandbox.run(&remote, &["rev-parse", "refs/yard/closed/t-7"]),
        saved.0
    );
    // On top of the head; the branch, the index and the files stay.
    assert_eq!(
        sandbox.run(&remote, &["rev-parse", "refs/yard/closed/t-7^"]),
        commit.0
    );
    assert_eq!(sandbox.git.current_head(&worktree).unwrap(), commit);
    let after = (
        index(&sandbox),
        sandbox.run(&worktree.path, &["status", "--porcelain"]),
    );
    assert_eq!(after, before);
    // Each file comes back from the ref; the ignored one is left out.
    let show =
        |path: &str| sandbox.run(&remote, &["show", &format!("refs/yard/closed/t-7:{path}")]);
    assert_eq!(show("committed"), "one");
    assert_eq!(show("untracked"), "two");
    assert_eq!(show("README"), "changed");
    assert_eq!(show("staged"), "three");
    let ignored = sandbox
        .git
        .run(
            &remote,
            &["cat-file", "-e", "refs/yard/closed/t-7:target/build"],
        )
        .unwrap();
    assert!(!ignored.success);
    // A second close replaces it; then the ref is deleted, twice.
    sandbox.write(&worktree.path, "untracked", "four\n");
    let again = sandbox.git.save_closed(REPO, TICKET).unwrap().unwrap();
    assert_eq!(
        sandbox.run(&remote, &["rev-parse", "refs/yard/closed/t-7"]),
        again.0
    );
    sandbox.git.delete_closed(REPO, TICKET).unwrap();
    sandbox.git.delete_closed(REPO, TICKET).unwrap();
    let gone = sandbox
        .git
        .run(
            &remote,
            &["rev-parse", "--verify", "--quiet", "refs/yard/closed/t-7"],
        )
        .unwrap();
    assert!(!gone.success);
}

/// `yard park bundle` (parks.md section 3b): a bundle of one ref at the
/// park's commit, which no remote ref holds, that a clone of the repo
/// fetches: the held head, and the commit a close would save, its
/// untracked files and its new workflow included.
#[test]
fn a_parks_commit_is_bundled_with_one_ref_for_a_clone_to_fetch() {
    let sandbox = Sandbox::new();
    let (worktree, commit) = dirty(&sandbox);
    sandbox.write(&worktree.path, ".github/workflows/ci.yml", "on: push\n");
    let taker = sandbox.checkout("taker");
    let file = sandbox.root.join("park.bundle");
    let fetched = |commit: &CommitSha| {
        let bytes = sandbox.git.bundle_commit(REPO, TICKET, commit).unwrap();
        fs::write(&file, bytes).unwrap();
        let heads = sandbox.run(&taker, &["bundle", "list-heads", file.to_str().unwrap()]);
        assert_eq!(heads, format!("{} refs/yard/bundle/t-7", commit.0));
        let file = file.to_str().unwrap();
        sandbox.run(&taker, &["fetch", "--quiet", file, "refs/yard/bundle/t-7"]);
        sandbox.run(&taker, &["rev-parse", "FETCH_HEAD"])
    };

    // The held head: committed, pushed nowhere.
    let remote = sandbox.root.join("remote.git");
    let held = sandbox
        .git
        .run(&remote, &["cat-file", "-e", &commit.0])
        .unwrap();
    assert!(!held.success);
    assert_eq!(fetched(&commit), commit.0);

    // The close's commit: the compare sees the new workflow, and the
    // bundle carries the untracked files.
    let closed = sandbox.git.closed_workflows(REPO, TICKET).unwrap().unwrap();
    let workflow = closed
        .files
        .iter()
        .find(|file| file.path == ".github/workflows/ci.yml")
        .unwrap();
    assert_eq!(workflow.head.as_deref(), Some("on: push\n"));
    assert_eq!(
        (workflow.remote.as_deref(), workflow.base.as_deref()),
        (None, None)
    );
    assert_eq!(fetched(&closed.commit), closed.commit.0);
    let show = |path: &str| sandbox.run(&taker, &["show", &format!("FETCH_HEAD:{path}")]);
    assert_eq!(show("untracked"), "two");
    assert_eq!(show(".github/workflows/ci.yml"), "on: push");
    // Nothing moved in the worktree, and no ref was left behind.
    assert_eq!(sandbox.git.current_head(&worktree).unwrap(), commit);
    let left = sandbox.run(&worktree.path, &["for-each-ref", "refs/yard/bundle/"]);
    assert_eq!(left, "");

    // A commit the worktree does not hold is refused.
    let unknown = CommitSha("0123456789abcdef0123456789abcdef01234567".to_string());
    let error = sandbox
        .git
        .bundle_commit(REPO, TICKET, &unknown)
        .unwrap_err();
    assert!(message(error).contains("does not hold"));
}

/// Two requests for one ticket share the bundle file in the git dir: the
/// clone's lock is held through the read and the removal, so each gets
/// its own commit's bundle whole.
#[test]
fn concurrent_bundle_requests_for_one_ticket_each_get_a_whole_bundle() {
    let sandbox = Sandbox::new();
    let (_worktree, commit) = dirty(&sandbox);
    let closed = sandbox.git.closed_workflows(REPO, TICKET).unwrap().unwrap();
    let commits = [commit, closed.commit];
    let taker = sandbox.checkout("taker");
    let results: Vec<(usize, Vec<u8>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..16)
            .map(|n| {
                let git = &sandbox.git;
                let commit = &commits[n % 2];
                scope.spawn(move || (n, git.bundle_commit(REPO, TICKET, commit).unwrap()))
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    for (n, bytes) in results {
        let file = sandbox.root.join(format!("concurrent-{n}.bundle"));
        fs::write(&file, bytes).unwrap();
        let heads = sandbox.run(&taker, &["bundle", "list-heads", file.to_str().unwrap()]);
        assert_eq!(heads, format!("{} refs/yard/bundle/t-7", commits[n % 2].0));
    }
}

#[test]
fn a_save_whose_push_fails_errs_and_leaves_the_worktree_as_it_was() {
    let sandbox = Sandbox::new();
    let (worktree, commit) = dirty(&sandbox);
    let hook = sandbox.root.join("remote.git/hooks/pre-receive");
    fs::write(&hook, "#!/bin/sh\necho refused by the test >&2\nexit 1\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let before = sandbox.run(&worktree.path, &["status", "--porcelain"]);
    let error = message(sandbox.git.save_closed(REPO, TICKET).unwrap_err());
    assert!(error.contains("refused by the test"), "{error}");
    assert_eq!(
        sandbox.run(&worktree.path, &["status", "--porcelain"]),
        before
    );
    assert_eq!(sandbox.git.current_head(&worktree).unwrap(), commit);
    assert!(worktree.path.join("untracked").exists());
}

#[test]
fn push_sends_the_branch_and_returns_its_head() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "work", "one\n");
    let commit = sandbox.git.commit(&worktree, "t-7: work").unwrap();
    assert_eq!(sandbox.git.push(&worktree, None).unwrap(), commit);
    assert_eq!(sandbox.remote_head("yard/t-7"), commit.0);
}

#[test]
fn push_sends_the_named_commit_not_whatever_the_branch_has_become() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "work", "one\n");
    let first = sandbox.git.commit(&worktree, "t-7: one").unwrap();
    sandbox.write(&worktree.path, "work", "two\n");
    sandbox.git.commit(&worktree, "t-7: two").unwrap();
    sandbox.git.push_commit(&worktree, &first, None).unwrap();
    assert_eq!(sandbox.remote_head("yard/t-7"), first.0);
}

#[test]
fn a_rejected_push_fails_with_stderr_and_never_forces() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    // Someone else puts a commit on the branch first.
    let other = sandbox.checkout("other");
    sandbox.run(&other, &["switch", "--quiet", "-c", "yard/t-7"]);
    sandbox.write(&other, "theirs", "theirs\n");
    sandbox.run(&other, &["add", "theirs"]);
    sandbox.run(&other, &["commit", "--quiet", "-m", "theirs"]);
    sandbox.run(&other, &["push", "--quiet", "origin", "yard/t-7"]);
    let theirs = sandbox.remote_head("yard/t-7");

    sandbox.write(&worktree.path, "mine", "mine\n");
    sandbox.git.commit(&worktree, "t-7: mine").unwrap();
    let error = message(sandbox.git.push(&worktree, None).unwrap_err());
    assert!(error.contains("git push"), "{error}");
    assert!(error.contains("rejected"), "{error}");
    assert_eq!(sandbox.remote_head("yard/t-7"), theirs);
}

#[test]
fn an_amended_pushed_head_is_pushed_as_a_fast_forward_with_the_same_tree() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "work", "one\n");
    sandbox.git.commit(&worktree, "t-7: one").unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    let pushed = sandbox.remote_head("yard/t-7");
    let own = CommitSha(pushed.clone());

    // A fix job amends the commit already on the remote.
    sandbox.write(&worktree.path, "work", "two\n");
    sandbox.run(&worktree.path, &["add", "work"]);
    sandbox.run(
        &worktree.path,
        &["commit", "--quiet", "--amend", "-m", "t-7: one"],
    );
    let tree = sandbox.run(&worktree.path, &["rev-parse", "HEAD^{tree}"]);

    sandbox.git.push(&worktree, Some(&own)).unwrap();
    let remote = sandbox.remote_head("yard/t-7");
    assert_ne!(remote, pushed);
    assert_eq!(
        sandbox.run(
            &worktree.path,
            &["rev-parse", &format!("{remote}^{{tree}}")]
        ),
        tree
    );
    assert_eq!(
        sandbox.run(&worktree.path, &["rev-parse", &format!("{remote}^")]),
        pushed
    );
}

#[test]
fn an_amended_head_on_a_tracked_branch_is_rebuilt_with_its_message_and_the_branch_moved() {
    let sandbox = Sandbox::new();
    let other = sandbox.checkout("other");
    sandbox.run(&other, &["checkout", "--quiet", "-b", "fix/thing"]);
    sandbox.write(&other, "old", "work\n");
    sandbox.run(&other, &["add", "old"]);
    sandbox.run(&other, &["commit", "--quiet", "-m", "old work"]);
    sandbox.run(&other, &["push", "--quiet", "origin", "fix/thing"]);
    let worktree = sandbox
        .git
        .worktree_on(REPO, TICKET, "fix/thing")
        .unwrap()
        .unwrap();
    sandbox.write(&worktree.path, "work", "one\n");
    sandbox.git.commit(&worktree, "t-7: one").unwrap();
    let pushed = sandbox.git.push(&worktree, None).unwrap();

    sandbox.write(&worktree.path, "work", "two\n");
    sandbox.run(&worktree.path, &["add", "work"]);
    sandbox.run(
        &worktree.path,
        &["commit", "--quiet", "--amend", "-m", "t-7: amended"],
    );
    let amended = sandbox.run(&worktree.path, &["rev-parse", "HEAD"]);

    let rebuilt = sandbox.git.push(&worktree, Some(&pushed)).unwrap();
    assert_ne!(rebuilt.0, amended);
    assert_eq!(sandbox.remote_head("fix/thing"), rebuilt.0);
    let parent = format!("{}^", rebuilt.0);
    assert_eq!(
        sandbox.run(&worktree.path, &["rev-parse", &parent]),
        pushed.0
    );
    let trees = |commit: &str| {
        sandbox.run(
            &worktree.path,
            &["rev-parse", &format!("{commit}^{{tree}}")],
        )
    };
    assert_eq!(trees(&rebuilt.0), trees(&amended));
    let message = sandbox.run(&worktree.path, &["show", "-s", "--format=%s", &rebuilt.0]);
    assert_eq!(message, "t-7: amended");
    // The push leaves the branch where the job left it; the conductor moves
    // it once the rebuild is recorded, with nothing else changed.
    assert_eq!(sandbox.run(&worktree.path, &["rev-parse", "HEAD"]), amended);
    sandbox
        .git
        .move_branch(&worktree, &CommitSha(amended.clone()), &rebuilt)
        .unwrap();
    assert_eq!(
        sandbox.run(&worktree.path, &["rev-parse", "HEAD"]),
        rebuilt.0
    );
    assert_eq!(sandbox.run(&worktree.path, &["status", "--porcelain"]), "");
}

/// Amends the pushed head of a tracked branch; returns the ticket's own last
/// push and the amended head.
fn amended_tracked(sandbox: &Sandbox) -> (Worktree, CommitSha, String) {
    let other = sandbox.checkout("other");
    sandbox.run(&other, &["checkout", "--quiet", "-b", "fix/thing"]);
    sandbox.write(&other, "old", "work\n");
    sandbox.run(&other, &["add", "old"]);
    sandbox.run(&other, &["commit", "--quiet", "-m", "old work"]);
    sandbox.run(&other, &["push", "--quiet", "origin", "fix/thing"]);
    let worktree = sandbox
        .git
        .worktree_on(REPO, TICKET, "fix/thing")
        .unwrap()
        .unwrap();
    sandbox.write(&worktree.path, "work", "one\n");
    sandbox.git.commit(&worktree, "t-7: one").unwrap();
    let pushed = sandbox.git.push(&worktree, None).unwrap();
    sandbox.write(&worktree.path, "work", "two\n");
    sandbox.run(&worktree.path, &["add", "work"]);
    sandbox.run(
        &worktree.path,
        &["commit", "--quiet", "--amend", "-m", "t-7: amended"],
    );
    let amended = sandbox.run(&worktree.path, &["rev-parse", "HEAD"]);
    (worktree, pushed, amended)
}

#[test]
fn a_rewritten_head_is_not_rebuilt_on_a_remote_head_another_pushed_and_this_clone_fetched() {
    let sandbox = Sandbox::new();
    let (worktree, pushed, amended) = amended_tracked(&sandbox);
    // Someone pushes on top of the ticket's push, and another lane's fetch
    // moves this clone's tracking ref to it before the push step runs.
    let other = sandbox.checkout("second");
    sandbox.run(&other, &["switch", "--quiet", "fix/thing"]);
    sandbox.write(&other, "theirs", "theirs\n");
    sandbox.run(&other, &["add", "theirs"]);
    sandbox.run(&other, &["commit", "--quiet", "-m", "theirs"]);
    sandbox.run(&other, &["push", "--quiet", "origin", "fix/thing"]);
    let theirs = sandbox.remote_head("fix/thing");
    sandbox.run(&worktree.path, &["fetch", "--quiet", "origin", "fix/thing"]);

    let error = sandbox.git.push(&worktree, Some(&pushed));
    assert!(error.is_err());
    assert_eq!(sandbox.remote_head("fix/thing"), theirs);
    assert_eq!(sandbox.run(&worktree.path, &["rev-parse", "HEAD"]), amended);
}

#[test]
fn a_failed_push_of_a_rebuilt_head_leaves_the_branch_where_the_job_left_it() {
    let sandbox = Sandbox::new();
    let (worktree, pushed, amended) = amended_tracked(&sandbox);
    // The remote refuses the push: its url is gone.
    sandbox.run(
        &worktree.path,
        &["remote", "set-url", "--push", "origin", "/nonexistent"],
    );
    assert!(sandbox.git.push(&worktree, Some(&pushed)).is_err());
    assert_eq!(sandbox.run(&worktree.path, &["rev-parse", "HEAD"]), amended);
}

#[test]
fn an_amended_sibling_head_is_pushed_as_a_merge_of_the_remote_tip_and_the_head() {
    let sandbox = Sandbox::new();
    let (worktree, _pushed, amended) = amended_tracked(&sandbox);
    let tip = sandbox.remote_head("fix/thing");
    // Same first parent as the remote tip, not a descendant of it.
    let sent = sandbox.git.push(&worktree, None).unwrap();
    let parents = sandbox.run(&worktree.path, &["rev-list", "--parents", "-n1", &sent.0]);
    let parents: Vec<&str> = parents.split_whitespace().skip(1).collect();
    assert_eq!(parents, [tip.as_str(), amended.as_str()]);
    assert_eq!(sandbox.remote_head("fix/thing"), sent.0);
    let tree = |c: &str| sandbox.run(&worktree.path, &["rev-parse", &format!("{c}^{{tree}}")]);
    assert_eq!(tree(&sent.0), tree(&amended));
}

/// t-1847: the empty commit has the head's tree and the head as its only
/// parent; asking again finds it, and the worktree does not move.
#[test]
fn an_empty_commit_is_pushed_once_on_the_named_head() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "new", "work\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    let head = sandbox.git.push(&worktree, None).unwrap();

    let EmptyPush::Pushed(empty) = sandbox.git.push_empty(&worktree, &head).unwrap() else {
        panic!("not pushed");
    };

    assert_ne!(empty, head);
    assert_eq!(sandbox.remote_head(&worktree.branch), empty.0);
    let rev = |rev: String| sandbox.run(&worktree.path, &["rev-parse", &rev]);
    assert_eq!(
        rev(format!("{empty}^{{tree}}")),
        rev(format!("{head}^{{tree}}"))
    );
    assert_eq!(rev(format!("{empty}^@")), head.0);
    assert_eq!(rev("HEAD".to_string()), head.0);
    assert_eq!(
        sandbox.git.push_empty(&worktree, &head).unwrap(),
        EmptyPush::Pushed(empty.clone())
    );
    assert_eq!(sandbox.remote_head(&worktree.branch), empty.0);
}

/// A branch someone else pushed to is left alone, and one that is gone from
/// the remote is not made again.
#[test]
fn no_empty_commit_is_pushed_over_another_head_or_a_deleted_branch() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "new", "work\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    let head = sandbox.git.push(&worktree, None).unwrap();
    let branch = worktree.branch.as_str();
    let other = sandbox.checkout("other");
    sandbox.run(&other, &["fetch", "--quiet", "origin", branch]);
    sandbox.run(
        &other,
        &["checkout", "--quiet", "-b", "theirs", "FETCH_HEAD"],
    );
    sandbox.write(&other, "theirs", "theirs\n");
    sandbox.run(&other, &["add", "theirs"]);
    sandbox.run(&other, &["commit", "--quiet", "-m", "theirs"]);
    let to = format!("theirs:refs/heads/{branch}");
    sandbox.run(&other, &["push", "--quiet", "origin", &to]);
    let theirs = sandbox.remote_head(branch);

    assert_eq!(
        sandbox.git.push_empty(&worktree, &head).unwrap(),
        EmptyPush::Other(CommitSha(theirs.clone()))
    );
    assert_eq!(sandbox.remote_head(branch), theirs);

    sandbox.run(&other, &["push", "--quiet", "origin", "--delete", branch]);
    let error = sandbox.git.push_empty(&worktree, &head).unwrap_err();
    assert!(
        matches!(error, PortError::BranchMissing { .. }),
        "{error:?}"
    );
}
