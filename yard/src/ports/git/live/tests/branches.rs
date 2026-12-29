//! Ancestry, conflicts left in progress, removal, timeouts and clone locks.

use super::*;

#[test]
fn a_fast_forward_to_main_is_a_main_merge() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let onto = sandbox.git.head(&worktree.path).unwrap();
    sandbox.push_to_main("other", "upstream", "upstream\n");
    let MergeMain::Merged(forward) = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("expected a fast-forward");
    };
    assert_eq!(forward.0, sandbox.remote_head("main"));
    assert!(
        sandbox
            .git
            .is_main_merge(&worktree, &forward, &onto)
            .unwrap()
    );
    // Main's head is no merge onto itself.
    assert!(
        !sandbox
            .git
            .is_main_merge(&worktree, &forward, &forward)
            .unwrap()
    );
}

/// A branch is on main once a merge of main into it would change nothing,
/// merged or not; main's commit that carries the change is the first one
/// touching the branch's own paths that holds the branch's files.
#[test]
fn already_on_main_names_mains_commit_once_the_branch_diff_is_empty() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "work", "one\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    assert_eq!(sandbox.git.already_on_main(&worktree).unwrap(), None);

    // Main lands the same change, then something unrelated, none merged into the branch.
    sandbox.push_to_main("same", "work", "one\n");
    let carrier = sandbox.remote_head("main");
    sandbox.push_to_main("later", "upstream", "upstream\n");
    assert_eq!(
        sandbox.git.already_on_main(&worktree).unwrap(),
        Some(OnMain {
            commit: Some(CommitSha(carrier))
        })
    );
}

/// Main landed the branch's commits whole (a merge or fast-forward, not a
/// squash) and the branch merged main: no commit is exclusive to it, and it
/// is still on main.
#[test]
fn already_on_main_holds_when_main_landed_the_branch_commits_whole() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "work", "one\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    sandbox.fast_forward_main_to_branch(&worktree.branch);
    sandbox.git.merge_main(&worktree).unwrap();
    assert_eq!(
        sandbox.git.already_on_main(&worktree).unwrap(),
        Some(OnMain { commit: None })
    );
}

/// Main reverting the change after the last fetch is seen: the branch
/// differs again.
#[test]
fn already_on_main_fetches_main_and_sees_a_revert() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "work", "one\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.push_to_main("same", "work", "one\n");
    assert!(sandbox.git.already_on_main(&worktree).unwrap().is_some());
    sandbox.push_to_main("revert", "work", "zero\n");
    assert_eq!(sandbox.git.already_on_main(&worktree).unwrap(), None);
}

#[test]
fn ahead_of_main_is_false_on_a_fresh_branch_and_true_after_a_commit() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    assert!(!sandbox.git.ahead_of_main(&worktree).unwrap());

    sandbox.write(&worktree.path, "work", "one\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    assert!(sandbox.git.ahead_of_main(&worktree).unwrap());
}

#[test]
fn is_ancestor_fetches_a_commit_someone_else_pushed_and_answers_both_ways() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "work", "one\n");
    let pushed = sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.git.push(&worktree, None).unwrap();

    // Someone else adds a commit to the branch. This worktree does not
    // have it until the ancestry check fetches the branch.
    let other = sandbox.checkout("other");
    sandbox.run(&other, &["switch", "--quiet", "yard/t-7"]);
    sandbox.write(&other, "theirs", "theirs\n");
    sandbox.run(&other, &["add", "theirs"]);
    sandbox.run(&other, &["commit", "--quiet", "-m", "theirs"]);
    sandbox.run(&other, &["push", "--quiet", "origin", "yard/t-7"]);
    let theirs = CommitSha(sandbox.remote_head("yard/t-7"));

    assert!(
        !sandbox
            .git
            .is_ancestor(&worktree, &theirs, &pushed)
            .unwrap()
    );
    assert!(
        sandbox
            .git
            .is_ancestor(&worktree, &pushed, &theirs)
            .unwrap()
    );
    // The base of the branch is in the history of what was pushed.
    let base = CommitSha(sandbox.remote_head("main"));
    assert!(sandbox.git.is_ancestor(&worktree, &base, &pushed).unwrap());
    // A commit git does not know is a failure to answer, not a no.
    let unknown = CommitSha("0".repeat(40));
    assert!(
        sandbox
            .git
            .is_ancestor(&worktree, &unknown, &pushed)
            .is_err()
    );
}

/// The ancestry check's fetch writes the shared `origin/<branch>` ref, so
/// it waits for the clone lock like every other writer of the clone.
#[test]
fn is_ancestor_waits_for_the_clone_lock_while_another_lane_holds_it() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "work", "one\n");
    let pushed = sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.git.push(&worktree, None).unwrap();

    let held = sandbox.git.lock_clone(Path::new(REPO)).unwrap();
    std::thread::scope(|scope| {
        let check = scope.spawn(|| sandbox.git.is_ancestor(&worktree, &pushed, &pushed));
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            !check.is_finished(),
            "the ancestry check fetched while the clone lock was held"
        );
        drop(held);
        assert!(check.join().unwrap().unwrap());
    });
}

#[test]
fn a_conflict_names_the_paths_and_main_and_is_left_in_progress_until_aborted() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "README", "mine\n");
    let mine = sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.push_to_main("other", "README", "theirs\n");

    let MergeMain::Conflict { main, paths } = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("expected a conflict");
    };
    assert_eq!(paths, ["README"]);
    let path = &worktree.path;
    assert_eq!(sandbox.run(path, &["rev-parse", "MERGE_HEAD"]), main.0);
    assert!(sandbox.git.changed(&worktree).unwrap());

    sandbox.git.abort_merge(&worktree).unwrap();
    sandbox.git.abort_merge(&worktree).unwrap();
    assert_eq!(sandbox.git.head(path).unwrap(), mine);
    assert_eq!(sandbox.run(path, &["status", "--porcelain"]), "");
    assert_eq!(fs::read_to_string(path.join("README")).unwrap(), "mine\n");
}

#[test]
fn a_merge_committed_with_markers_is_seen_and_reset_drops_it() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "README", "mine\n");
    let mine = sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.push_to_main("other", "README", "theirs\n");
    let MergeMain::Conflict { main, paths } = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("expected a conflict");
    };
    let merged = sandbox.git.commit(&worktree, "t-7: merge main").unwrap();
    assert_eq!(
        sandbox.git.parents(&worktree, &merged).unwrap(),
        [mine.clone(), main]
    );
    assert_eq!(
        sandbox.git.conflict_markers(&worktree, &paths).unwrap(),
        ["README"]
    );

    sandbox.git.reset(&worktree, &mine).unwrap();
    assert_eq!(sandbox.git.head(&worktree.path).unwrap(), mine);
    assert_eq!(sandbox.git.parents(&worktree, &mine).unwrap().len(), 1);
    assert!(
        sandbox
            .git
            .conflict_markers(&worktree, &paths)
            .unwrap()
            .is_empty()
    );
}

/// A merge of main into a branch that both rewrote `file` from `base`, committed with
/// `resolved` as the file's content: the conflicted paths and the markers
/// `conflict_markers` sees in them.
fn merged_with(
    file: &str,
    base: &str,
    mine: &str,
    theirs: &str,
    resolved: &str,
) -> (Vec<String>, Vec<String>) {
    let sandbox = Sandbox::new();
    sandbox.push_to_main("base", file, base);
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, file, mine);
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.push_to_main("other", file, theirs);
    let MergeMain::Conflict { paths, .. } = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("expected a conflict");
    };
    sandbox.write(&worktree.path, file, resolved);
    sandbox.git.commit(&worktree, "t-7: merge main").unwrap();
    let markers = sandbox.git.conflict_markers(&worktree, &paths).unwrap();
    (paths, markers)
}

#[test]
fn a_conflicted_path_git_would_quote_is_named_and_searched_as_stored() {
    let file = "src/caf\u{e9}.rs";
    let (paths, markers) =
        merged_with(file, "base\n", "mine\n", "theirs\n", "<<<<<<< HEAD\nmine\n");
    assert_eq!(paths, [file]);
    assert_eq!(markers, [file]);
}

#[test]
fn a_leftover_separator_is_a_marker_but_one_both_parents_hold_is_not() {
    let (_, markers) = merged_with(
        "notes.md",
        "base\n",
        "mine\n",
        "theirs\n",
        "mine\n=======\ntheirs\n",
    );
    assert_eq!(markers, ["notes.md"]);
    let title = "Title\n=======\nbase\n";
    let (_, markers) = merged_with(
        "notes.md",
        title,
        "Title\n=======\nmine\n",
        "Title\n=======\ntheirs\n",
        "Title\n=======\nmine\ntheirs\n",
    );
    assert!(markers.is_empty(), "{markers:?}");
    // A separator both parents took from the base does not hide a
    // leftover one.
    let (_, markers) = merged_with(
        "notes.md",
        title,
        "Title\n=======\nmine\n",
        "Title\n=======\ntheirs\n",
        "Title\n=======\nmine\n=======\ntheirs\n",
    );
    assert_eq!(markers, ["notes.md"]);
}

/// Each side adds its own Markdown heading: a merge that keeps both keeps
/// both underlines, which is no leftover separator.
/// Each side rewrites the base's heading. Keeping both is the same text
/// as the conflict with only its outer marker lines removed, so it is
/// taken for a leftover separator and parks.
#[test]
fn keeping_both_rewrites_of_a_base_heading_cannot_be_told_from_a_leftover_and_parks() {
    let kept_both = "Mine\n=======\nTheirs\n=======\nx\n";
    let (_, markers) = merged_with(
        "notes.md",
        "Title\n=======\nx\n",
        "Mine\n=======\nx\n",
        "Theirs\n=======\nx\n",
        kept_both,
    );
    assert_eq!(markers, ["notes.md"]);
}

#[test]
fn a_merge_keeping_a_heading_from_each_side_has_no_marker() {
    let (_, markers) = merged_with(
        "notes.md",
        "base\n",
        "Mine\n=======\nbase\n",
        "Theirs\n=======\nbase\n",
        "Mine\n=======\nTheirs\n=======\nbase\n",
    );
    assert!(markers.is_empty(), "{markers:?}");
    let (_, markers) = merged_with(
        "notes.md",
        "base\n",
        "Mine\n=======\nbase\n",
        "Theirs\n=======\nbase\n",
        "Mine\n=======\n=======\nTheirs\n=======\nbase\n",
    );
    assert_eq!(markers, ["notes.md"]);
}

#[test]
fn a_hook_child_holding_the_output_does_not_hold_the_call() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::Instant;

    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let hooks = sandbox.run(&worktree.path, &["rev-parse", "--git-path", "hooks"]);
    let hook = worktree.path.join(hooks).join("pre-commit");
    fs::create_dir_all(hook.parent().unwrap()).unwrap();
    // The background sleep inherits git's stdout and stderr, and runs far
    // past the limit below: a call that waits for it cannot pass.
    fs::write(&hook, "#!/bin/sh\nsleep 120 &\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    sandbox.write(&worktree.path, "work", "one\n");

    let start = Instant::now();
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    // Generous enough for a loaded host; a wait on the child takes 120 s.
    assert!(
        start.elapsed() < Duration::from_secs(30),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn removing_a_worktree_deletes_it_and_its_build_output_and_keeps_the_branch() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, ".gitignore", "target/\n");
    let commit = sandbox.git.commit(&worktree, "t-7: work").unwrap();
    fs::create_dir(worktree.path.join("target")).unwrap();
    sandbox.write(&worktree.path, "target/out", "built\n");
    sandbox.write(&worktree.path, "scratch", "untracked\n");

    assert_eq!(sandbox.git.remove_worktree(REPO, TICKET).unwrap(), worktree);
    assert!(!worktree.path.exists());
    let clone = sandbox.git.clones.join(REPO);
    assert_eq!(sandbox.run(&clone, &["rev-parse", "yard/t-7"]), commit.0);
    // Gone already: a second removal succeeds, and the ticket can start again.
    sandbox.git.remove_worktree(REPO, TICKET).unwrap();
    // One that was never made is removed with success too.
    sandbox.git.remove_worktree(REPO, TicketId(8)).unwrap();
    assert_eq!(sandbox.git.worktree(REPO, TICKET).unwrap(), worktree);
}

#[test]
fn deleting_the_remote_branch_removes_it_and_one_already_gone_is_success() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "work", "done\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    let remote = sandbox.root.join("remote.git");
    assert_eq!(
        sandbox.run(&remote, &["branch", "--list", "yard/t-7"]),
        "yard/t-7"
    );

    assert_eq!(
        sandbox.git.delete_branch(REPO, TICKET, None).unwrap(),
        "yard/t-7"
    );
    assert_eq!(sandbox.run(&remote, &["branch", "--list", "yard/t-7"]), "");
    // A never-created branch is already gone.
    assert_eq!(
        sandbox.git.delete_branch(REPO, TicketId(8), None).unwrap(),
        "yard/t-8"
    );
    // A reopened ticket can push new work and close again.
    sandbox.write(&worktree.path, "work", "new work\n");
    sandbox.git.commit(&worktree, "t-7: new work").unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    sandbox.git.delete_branch(REPO, TICKET, None).unwrap();
    assert_eq!(sandbox.run(&remote, &["branch", "--list", "yard/t-7"]), "");
    // A retry after deletion succeeds too.
    sandbox.git.delete_branch(REPO, TICKET, None).unwrap();
}

#[test]
fn interrupted_guard_write_does_not_block_the_next_close() {
    use std::io::Write;
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    let dir = sandbox.git.clones.join(".yard-deletes").join(REPO);
    fs::create_dir_all(&dir).unwrap();
    let guard = dir.join("t-7-branch");
    let error = super::super::port::publish_delete_guard(&dir, &guard, |file| {
        file.write_all(b"partial")?;
        Err(std::io::Error::other("interrupted write"))
    })
    .unwrap_err();
    assert_eq!(error.to_string(), "interrupted write");
    assert!(!guard.exists());
    sandbox.git.delete_branch(REPO, TICKET, None).unwrap();
    assert_eq!(
        sandbox.run(
            &sandbox.root.join("remote.git"),
            &["branch", "--list", "yard/t-7"]
        ),
        ""
    );
}

#[test]
fn a_branch_advanced_after_inspection_is_kept() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    let other = sandbox.checkout("other");
    sandbox.run(&other, &["switch", "--quiet", "yard/t-7"]);
    sandbox.write(&other, "new", "new work\n");
    sandbox.run(&other, &["add", "new"]);
    sandbox.run(&other, &["commit", "--quiet", "-m", "new work"]);
    sandbox.run(
        &other,
        &["push", "--quiet", "origin", "HEAD:refs/heads/new-work"],
    );
    let remote = sandbox.root.join("remote.git");
    let new_head = sandbox.run(&remote, &["rev-parse", "refs/heads/new-work"]);
    // Serve the inspected old head, then advance it before ls-remote returns.
    let upload = sandbox.root.join("upload-pack");
    let marker = sandbox.root.join("advance-once");
    fs::write(&marker, "").unwrap();
    fs::write(&upload, format!("#!/bin/sh\ngit-upload-pack \"$@\"\nif test -f '{}'; then rm '{}'; git --git-dir='{}' update-ref refs/heads/yard/t-7 {}; fi\n", marker.display(), marker.display(), remote.display(), new_head)).unwrap();
    fs::set_permissions(&upload, fs::Permissions::from_mode(0o755)).unwrap();
    let clone = sandbox.git.clones.join(REPO);
    sandbox.run(
        &clone,
        &[
            "config",
            "remote.origin.uploadpack",
            upload.to_str().unwrap(),
        ],
    );

    let result = sandbox.git.delete_branch(REPO, TICKET, None);
    let remaining = sandbox.run(&remote, &["branch", "--list", "yard/t-7"]);
    assert_eq!(
        remaining, "yard/t-7",
        "new head {new_head} was deleted; result: {result:?}"
    );
    assert!(result.is_err(), "close unexpectedly succeeded: {result:?}");
    assert_eq!(sandbox.remote_head("yard/t-7"), new_head);
    let error = sandbox
        .git
        .delete_branch(REPO, TICKET, None)
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("yard/t-7") && error.contains(&new_head),
        "{error}"
    );
    assert_eq!(sandbox.remote_head("yard/t-7"), new_head);
}

#[test]
fn saved_refs_advanced_after_inspection_survive_cleanup_and_retry() {
    for (reference, closed) in [
        ("refs/yard/wip/yard/t-7", false),
        ("refs/yard/closed/t-7", true),
    ] {
        let sandbox = Sandbox::new();
        let remote = sandbox.root.join("remote.git");
        let old = sandbox.remote_head("main");
        sandbox.run(&remote, &["update-ref", reference, &old]);
        sandbox.push_to_main("other", "new", "new work\n");
        let new_head = sandbox.remote_head("main");
        let upload = sandbox.root.join("upload-pack");
        let marker = sandbox.root.join("advance-once");
        fs::write(&marker, "").unwrap();
        fs::write(&upload, format!("#!/bin/sh\ngit-upload-pack \"$@\"\nif test -f '{}'; then rm '{}'; git --git-dir='{}' update-ref '{}' {}; fi\n", marker.display(), marker.display(), remote.display(), reference, new_head)).unwrap();
        fs::set_permissions(&upload, fs::Permissions::from_mode(0o755)).unwrap();
        let clone = sandbox.git.clones.join(REPO);
        sandbox.run(
            &clone,
            &[
                "config",
                "remote.origin.uploadpack",
                upload.to_str().unwrap(),
            ],
        );
        let delete = || {
            if closed {
                sandbox.git.delete_closed(REPO, TICKET)
            } else {
                sandbox.git.delete_branch(REPO, TICKET, None).map(|_| ())
            }
        };
        // WIP is inspected after the branch, so advance on the second lookup.
        if !closed {
            // The hook fires on every lookup; arm it only for the WIP lookup.
            fs::write(&upload, format!("#!/bin/sh\ngit-upload-pack \"$@\"\nif test -f '{}'; then if test -f '{}'; then rm '{}'; git --git-dir='{}' update-ref '{}' {}; else touch '{}'; fi; fi\n", marker.display(), sandbox.root.join("seen").display(), marker.display(), remote.display(), reference, new_head, sandbox.root.join("seen").display())).unwrap();
        }
        let error = delete().unwrap_err().to_string();
        assert!(
            error.contains(reference) && error.contains(&new_head),
            "{error}"
        );
        assert_eq!(sandbox.run(&remote, &["rev-parse", reference]), new_head);
        let error = delete().unwrap_err().to_string();
        assert!(
            error.contains(reference) && error.contains(&new_head),
            "{error}"
        );
        assert_eq!(sandbox.run(&remote, &["rev-parse", reference]), new_head);
    }
}

#[test]
fn recreated_saved_refs_can_be_deleted_after_a_prior_cleanup() {
    for (reference, closed) in [
        ("refs/yard/wip/yard/t-7", false),
        ("refs/yard/closed/t-7", true),
    ] {
        let sandbox = Sandbox::new();
        let remote = sandbox.root.join("remote.git");
        let old = sandbox.remote_head("main");
        sandbox.run(&remote, &["update-ref", reference, &old]);
        let delete = || {
            if closed {
                sandbox.git.delete_closed(REPO, TICKET)
            } else {
                sandbox.git.delete_branch(REPO, TICKET, None).map(|_| ())
            }
        };
        delete().unwrap();
        sandbox.push_to_main("other", "new", "new work\n");
        let new = sandbox.remote_head("main");
        sandbox.run(&remote, &["update-ref", reference, &new]);
        delete().unwrap();
        assert!(
            !sandbox
                .git
                .run(&remote, &["rev-parse", "--verify", "--quiet", reference])
                .unwrap()
                .success
        );
    }
}

#[test]
fn an_imported_branch_is_deleted_though_no_worktree_was_ever_made() {
    let sandbox = Sandbox::new();
    let other = sandbox.checkout("other");
    sandbox.run(&other, &["checkout", "--quiet", "-b", "fix/thing"]);
    sandbox.write(&other, "old", "work\n");
    sandbox.run(&other, &["add", "old"]);
    sandbox.run(&other, &["commit", "--quiet", "-m", "old work"]);
    sandbox.run(&other, &["push", "--quiet", "origin", "fix/thing"]);
    let remote = sandbox.root.join("remote.git");
    assert_eq!(
        sandbox.run(&remote, &["branch", "--list", "fix/thing"]),
        "fix/thing"
    );

    let deleted = sandbox
        .git
        .delete_branch(REPO, TICKET, Some("fix/thing"))
        .unwrap();

    assert_eq!(deleted, "fix/thing");
    assert_eq!(sandbox.run(&remote, &["branch", "--list", "fix/thing"]), "");
}

#[test]
fn a_branch_another_actor_deletes_between_the_look_and_the_push_is_still_deleted() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "work", "done\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    // The remote deletes the branch as the push arrives, then refuses it.
    let remote = sandbox.root.join("remote.git");
    let hook = remote.join("hooks").join("pre-receive");
    fs::write(
        &hook,
        "#!/bin/sh\ngit update-ref -d refs/heads/yard/t-7\nexit 1\n",
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();

    assert_eq!(
        sandbox.git.delete_branch(REPO, TICKET, None).unwrap(),
        "yard/t-7"
    );
    assert_eq!(sandbox.run(&remote, &["branch", "--list", "yard/t-7"]), "");
    // The rejected push lost its answer after the remote removed the ref.
    // The guard is cleared, so a recreated branch can be closed again.
    assert!(
        !sandbox
            .git
            .clones
            .join(".yard-deletes")
            .join(REPO)
            .join("t-7-branch")
            .exists()
    );
    fs::remove_file(hook).unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    sandbox.git.delete_branch(REPO, TICKET, None).unwrap();
    assert_eq!(sandbox.run(&remote, &["branch", "--list", "yard/t-7"]), "");
}

#[test]
fn a_worktree_git_cannot_remove_while_registered_is_an_error_and_survives() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    // A broken `.git` file: git refuses to remove it, yet still lists it.
    sandbox.write(&worktree.path, ".git", "not a gitdir\n");

    let error = message(sandbox.git.remove_worktree(REPO, TICKET).unwrap_err());

    assert!(error.contains("worktree remove"), "{error}");
    assert!(worktree.path.join("README").exists());
}

#[test]
fn an_unregistered_leftover_directory_is_removed() {
    let sandbox = Sandbox::new();
    let path = sandbox.git.worktrees.join(REPO).join(TICKET.to_string());
    fs::create_dir_all(&path).unwrap();
    sandbox.write(&path, "scratch", "left behind\n");

    sandbox.git.remove_worktree(REPO, TICKET).unwrap();

    assert!(!path.exists());
}

#[test]
fn a_command_past_its_timeout_is_killed() {
    let mut sandbox = Sandbox::new();
    sandbox.git.timeout = Duration::ZERO;
    let error = message(sandbox.git.worktree(REPO, TICKET).unwrap_err());
    assert!(error.contains("timed out"), "{error}");
}

/// Two lanes in one clone, each with its own adapter as two passes
/// have: while main moves, each fetches, adds and removes its worktree
/// and pushes its branch, at the same moments. Git refuses a second
/// writer to a shared ref, so without the clone lock these fail with
/// `cannot lock ref`.
#[test]
fn two_lanes_write_one_clone_at_once() {
    let sandbox = Sandbox::new();
    let mover = sandbox.checkout("mover");
    let lanes = [TicketId(1), TicketId(2)];
    let barrier = std::sync::Barrier::new(lanes.len());
    for round in 0..3 {
        sandbox.write(&mover, "README", &format!("round {round}\n"));
        sandbox.run(&mover, &["commit", "--quiet", "-am", "main moves"]);
        sandbox.run(&mover, &["push", "--quiet", "origin", "main"]);
        std::thread::scope(|scope| {
            let mut lanes_failed = Vec::new();
            for ticket in lanes {
                let barrier = &barrier;
                let git = LiveGit::new(&sandbox.git.clones, &sandbox.git.worktrees);
                // Each step waits for the other lane even after a
                // failure, so a failure ends the test instead of hanging it.
                lanes_failed.push(scope.spawn(move || {
                    let mut failed = Vec::new();
                    barrier.wait();
                    let worktree = git.worktree(REPO, ticket);
                    barrier.wait();
                    if let Ok(worktree) = &worktree {
                        failed.extend(git.merge_main(worktree).err());
                    }
                    barrier.wait();
                    if let Ok(worktree) = &worktree {
                        failed.extend(git.push(worktree, None).err());
                    }
                    barrier.wait();
                    failed.extend(worktree.err());
                    failed.extend(git.remove_worktree(REPO, ticket).err());
                    failed
                }));
            }
            for lane in lanes_failed {
                let failed = lane.join().unwrap();
                assert!(failed.is_empty(), "round {round}: {failed:?}");
            }
        });
    }
}

/// A later edit of the same file, elsewhere in it, is not the commit that
/// carries the branch's change.
#[test]
fn already_on_main_does_not_name_a_later_edit_of_the_same_file() {
    let sandbox = Sandbox::new();
    sandbox.push_to_main("base", "shared", "a\nb\nc\nd\ne\nf\ng\nh\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "shared", "A\nb\nc\nd\ne\nf\ng\nh\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();

    sandbox.push_to_main("same", "shared", "A\nb\nc\nd\ne\nf\ng\nh\n");
    let carrier = sandbox.remote_head("main");
    sandbox.push_to_main("edit", "shared", "A\nb\nc\nd\ne\nf\ng\nH\n");
    assert_eq!(
        sandbox.git.already_on_main(&worktree).unwrap(),
        Some(OnMain {
            commit: Some(CommitSha(carrier))
        })
    );
}
