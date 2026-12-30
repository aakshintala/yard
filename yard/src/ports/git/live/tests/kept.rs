//! A save a reroot keeps aside for the next job (t-747): the worktree is clean
//! until a job's start lays it over.

use super::worktree::elsewhere;
use super::*;

#[test]
fn a_rerooted_worktree_with_saved_work_lets_the_merge_of_main_pass() {
    let sandbox = Sandbox::new();
    let (worktree, _) = dirty(&sandbox);
    sandbox.git.push(&worktree, None).unwrap();
    sandbox.git.save_wip(&worktree).unwrap();
    let clone = sandbox.git.clones.join(REPO);
    let path = worktree.path.to_str().unwrap().to_string();
    sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
    sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
    // Main moves a file the saved work also changed.
    sandbox.push_to_main("other", "README", "from main\n");
    // The reroot of a pass whose next step is yardd's, as at `wait_ci`.
    let located = sandbox
        .git
        .locate(REPO, TICKET, &elsewhere(), None, &Start::Wip)
        .unwrap();
    let Located::Rerooted { worktree, .. } = located else {
        panic!("{located:?}")
    };
    let merged = sandbox.git.merge_main(&worktree);
    assert!(matches!(merged, Ok(MergeMain::Merged(_))), "{merged:?}");
}

#[test]
fn a_refused_merge_save_keeps_main_and_work_set_aside() {
    let sandbox = Sandbox::new();
    let (old, _) = rerooted_from_a_save(&sandbox);
    sandbox.push_to_main("other", "upstream", "upstream\n");
    let worktree = locate_wip(&sandbox);
    let MergeMain::Merged(_) = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("main did not merge")
    };
    // GitHub refuses workflow pushes; a local refusing remote exercises
    // the same save error without requiring a credential.
    let hook = sandbox.root.join("remote.git/hooks/pre-receive");
    fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(sandbox.git.save_wip(&worktree).is_err());
    let kept = sandbox
        .git
        .keep_refused_save(REPO, TICKET, &worktree)
        .unwrap();
    for (path, expected) in [
        ("upstream", "upstream"),
        ("README", "changed"),
        ("untracked", "two"),
    ] {
        let content = sandbox.run(&worktree.path, &["show", &format!("{}:{path}", kept.0)]);
        assert_eq!(content.trim(), expected, "{path}");
    }
    assert_eq!(old.branch, worktree.branch);
}

#[test]
fn a_job_after_the_merge_of_main_gets_the_saved_work_back_on_the_merged_head() {
    let sandbox = Sandbox::new();
    let (worktree, _) = dirty(&sandbox);
    sandbox.git.push(&worktree, None).unwrap();
    sandbox.git.save_wip(&worktree).unwrap();
    let clone = sandbox.git.clones.join(REPO);
    let path = worktree.path.to_str().unwrap().to_string();
    sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
    sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
    sandbox.push_to_main("other", "upstream", "upstream\n");
    let located = sandbox
        .git
        .locate(REPO, TICKET, &elsewhere(), None, &Start::Wip)
        .unwrap();
    let Located::Rerooted { worktree, .. } = located else {
        panic!("{located:?}")
    };
    let MergeMain::Merged(merged) = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("main did not merge")
    };
    // The job's start: the save goes over the merged head as changes,
    // once.
    assert!(sandbox.git.restore_saved(&worktree).unwrap().is_some());
    assert_eq!(sandbox.git.head(&worktree.path).unwrap(), merged);
    let mut paths = sandbox.git.uncommitted(&worktree.path).unwrap();
    paths.sort();
    assert_eq!(paths, ["README", "staged", "untracked"]);
    assert_eq!(
        fs::read_to_string(worktree.path.join("README")).unwrap(),
        "changed\n"
    );
    assert_eq!(
        fs::read_to_string(worktree.path.join("upstream")).unwrap(),
        "upstream\n"
    );
    assert_eq!(sandbox.git.restore_saved(&worktree).unwrap(), None);
}

/// The worktree `dirty` made, saved and lost, rerooted from its save.
fn rerooted_from_a_save(sandbox: &Sandbox) -> (Worktree, CommitSha) {
    let (worktree, commit) = dirty(sandbox);
    sandbox.git.push(&worktree, None).unwrap();
    sandbox.git.save_wip(&worktree).unwrap();
    let clone = sandbox.git.clones.join(REPO);
    let path = worktree.path.to_str().unwrap().to_string();
    sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
    sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
    (worktree, commit)
}

fn locate_wip(sandbox: &Sandbox) -> Worktree {
    let located = sandbox
        .git
        .locate(REPO, TICKET, &elsewhere(), None, &Start::Wip)
        .unwrap();
    let Located::Rerooted { worktree, .. } = located else {
        panic!("{located:?}")
    };
    worktree
}

#[test]
fn a_save_conflicting_with_a_merged_head_is_laid_over_as_conflict_markers() {
    let sandbox = Sandbox::new();
    rerooted_from_a_save(&sandbox);
    // Main changes the file the save also changes; the branch's own
    // commits leave it alone, so the merge of main is clean.
    sandbox.push_to_main("other", "README", "from main\n");
    let worktree = locate_wip(&sandbox);
    let MergeMain::Merged(merged) = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("main did not merge")
    };
    assert!(sandbox.git.restore_saved(&worktree).unwrap().is_some());
    assert_eq!(sandbox.git.head(&worktree.path).unwrap(), merged);
    let readme = fs::read_to_string(worktree.path.join("README")).unwrap();
    assert!(readme.contains("<<<<<<<"), "{readme}");
    assert!(readme.contains("from main"), "{readme}");
    assert!(readme.contains("changed"), "{readme}");
    // The rest of the save came over whole, and it is consumed.
    assert_eq!(
        fs::read_to_string(worktree.path.join("untracked")).unwrap(),
        "two\n"
    );
    assert_eq!(sandbox.git.restore_saved(&worktree).unwrap(), None);
}

#[test]
fn a_merge_repair_with_a_kept_save_keeps_its_merge_and_gets_the_save_beside_it() {
    let sandbox = Sandbox::new();
    rerooted_from_a_save(&sandbox);
    // Main changes a file the branch's own commit made: the merge of
    // main conflicts and is left in progress for a repair job.
    sandbox.push_to_main("other", "committed", "from main\n");
    let worktree = locate_wip(&sandbox);
    let MergeMain::Conflict { paths, .. } = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("main merged")
    };
    assert_eq!(paths, ["committed"]);
    // The repair job's start: the save is laid beside the unresolved merge,
    // whose markers stay as the merge left them.
    let before = fs::read_to_string(worktree.path.join("committed")).unwrap();
    assert!(before.contains("<<<<<<<"), "{before}");
    assert!(sandbox.git.restore_saved(&worktree).unwrap().is_some());
    assert!(
        fs::read_to_string(worktree.path.join("committed"))
            .unwrap()
            .contains("<<<<<<<")
    );
    assert_eq!(
        fs::read_to_string(worktree.path.join("untracked")).unwrap(),
        "two\n"
    );
    assert!(sandbox.git.pending_save(&worktree.path).unwrap().is_none());
}

/// t-2902: a stopped merge's save includes main's changes, but the new
/// worktree takes those from its new merge and restores only the job's work.
#[test]
fn a_save_of_a_stopped_merge_restores_only_the_jobs_work_over_the_new_merge() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "committed", "one\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    sandbox.push_to_main("other", "committed", "from main\n");
    sandbox.push_to_main("another", "clean", "from main\n");
    let merge = sandbox.git.merge_main(&worktree).unwrap();
    assert!(matches!(merge, MergeMain::Conflict { .. }), "{merge:?}");
    sandbox.write(&worktree.path, "committed", "half resolved\n");
    sandbox.git.save_wip(&worktree).unwrap();
    // The new host merges a later main, with another version of a clean
    // merge file. The older version is not the repair job's saved work.
    sandbox.push_to_main("later", "clean", "newer main\n");
    let clone = sandbox.git.clones.join(REPO);
    let path = worktree.path.to_str().unwrap().to_string();
    sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
    sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);

    let worktree = locate_wip(&sandbox);
    assert!(!sandbox.git.changed(&worktree).unwrap());
    assert!(matches!(
        sandbox.git.merge_main(&worktree).unwrap(),
        MergeMain::Conflict { .. }
    ));
    assert!(sandbox.git.restore_saved(&worktree).unwrap().is_some());
    let read = |name: &str| fs::read_to_string(worktree.path.join(name)).unwrap();
    assert_eq!(read("committed"), "half resolved\n");
    assert!(!worktree.path.join("committed.yard-saved").exists());
    assert_eq!(read("clean"), "newer main\n");
    assert!(!worktree.path.join("clean.yard-saved").exists());
    // A repair can consume the real saved work, commit the merge, and leave
    // no yard-written file to park the ticket again.
    sandbox.run(&worktree.path, &["add", "committed"]);
    sandbox.run(&worktree.path, &["commit", "--quiet", "--no-edit"]);
    assert!(!sandbox.git.changed(&worktree).unwrap());
}

#[test]
fn a_reroot_that_stopped_before_it_was_in_place_is_made_again_with_its_save() {
    let sandbox = Sandbox::new();
    rerooted_from_a_save(&sandbox);
    let worktree = locate_wip(&sandbox);
    // The process stopped with the worktree made beside its path and not
    // yet moved: the real path is not usable, the staging one is.
    let clone = sandbox.git.clones.join(REPO);
    let staging = super::super::restoring(&worktree.path);
    sandbox.run(
        &clone,
        &[
            "worktree",
            "move",
            worktree.path.to_str().unwrap(),
            staging.to_str().unwrap(),
        ],
    );
    assert!(!worktree.path.exists());
    let again = locate_wip(&sandbox);
    assert_eq!(again.path, worktree.path);
    assert!(!sandbox.git.changed(&again).unwrap());
    assert!(sandbox.git.restore_saved(&again).unwrap().is_some());
    assert_eq!(
        fs::read_to_string(again.path.join("untracked")).unwrap(),
        "two\n"
    );
    assert!(!staging.exists());
}

#[test]
fn a_reroot_that_stopped_inside_worktree_add_never_leaves_its_path_usable_without_its_save() {
    let sandbox = Sandbox::new();
    rerooted_from_a_save(&sandbox);
    // `worktree add` makes the worktree, then its `post-checkout` hook
    // fails: the process stopped after the add, before the note of the
    // save was written.
    let clone = sandbox.git.clones.join(REPO);
    let hook = clone.join(".git/hooks/post-checkout");
    fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let located = sandbox
        .git
        .locate(REPO, TICKET, &elsewhere(), None, &Start::Wip);
    assert!(located.is_err(), "{located:?}");
    let path = sandbox
        .git
        .located(&super::super::repo_path(REPO).unwrap(), TICKET)
        .path;
    assert!(!path.exists());
    // The next call makes it again, and the save is still its own.
    fs::remove_file(&hook).unwrap();
    let again = locate_wip(&sandbox);
    assert_eq!(again.path, path);
    assert!(sandbox.git.restore_saved(&again).unwrap().is_some());
    assert_eq!(
        fs::read_to_string(again.path.join("untracked")).unwrap(),
        "two\n"
    );
}

#[test]
fn a_save_kept_across_a_clean_merge_of_main_is_laid_over_after_the_next_move() {
    let sandbox = Sandbox::new();
    rerooted_from_a_save(&sandbox);
    sandbox.push_to_main("other", "upstream", "upstream\n");
    let worktree = locate_wip(&sandbox);
    let MergeMain::Merged(merged) = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("main did not merge")
    };
    sandbox.git.push(&worktree, None).unwrap();
    // The ticket moves again before a job, and the pushed head is no
    // descendant of the save.
    let clone = sandbox.git.clones.join(REPO);
    let path = worktree.path.to_str().unwrap().to_string();
    sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
    sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
    let again = locate_wip(&sandbox);
    assert_eq!(sandbox.git.head(&again.path).unwrap(), merged);
    assert!(!sandbox.git.changed(&again).unwrap());
    assert!(sandbox.git.restore_saved(&again).unwrap().is_some());
    assert_eq!(
        fs::read_to_string(again.path.join("untracked")).unwrap(),
        "two\n"
    );
    assert_eq!(
        fs::read_to_string(again.path.join("upstream")).unwrap(),
        "upstream\n"
    );
}

#[test]
fn a_save_after_a_stopped_repair_holds_the_work_the_repair_was_given() {
    let sandbox = Sandbox::new();
    rerooted_from_a_save(&sandbox);
    sandbox.push_to_main("other", "committed", "from main\n");
    let worktree = locate_wip(&sandbox);
    let MergeMain::Conflict { .. } = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("main merged")
    };
    assert!(sandbox.git.restore_saved(&worktree).unwrap().is_some());
    // The repair job stops with its merge unresolved, and its worktree
    // is saved over the ref that holds the first save.
    let saved = sandbox.git.save_wip(&worktree).unwrap();
    let clone = sandbox.git.clones.join(REPO);
    let files = sandbox.run(&clone, &["ls-tree", "-r", "--name-only", &saved.0]);
    let files: Vec<&str> = files.lines().collect();
    assert!(files.contains(&"untracked"), "{files:?}");
    assert!(files.contains(&"staged"), "{files:?}");
    assert!(sandbox.git.is_save(&clone, &saved.0).unwrap());
    // The repair job was given the save, so none is kept for a later job.
    assert!(sandbox.git.pending_save(&worktree.path).unwrap().is_none());
}

#[test]
fn a_kept_save_that_cannot_be_read_is_an_error_not_no_save() {
    let sandbox = Sandbox::new();
    rerooted_from_a_save(&sandbox);
    let worktree = locate_wip(&sandbox);
    let kept = sandbox.git.kept_save(&worktree.path).unwrap();
    fs::remove_file(&kept).unwrap();
    fs::create_dir(&kept).unwrap();
    assert!(sandbox.git.restore_saved(&worktree).is_err());
    assert!(sandbox.git.save_wip(&worktree).is_err());
}

#[test]
fn a_restore_stopped_after_the_index_reset_is_finished_by_the_next_one() {
    let sandbox = Sandbox::new();
    rerooted_from_a_save(&sandbox);
    let worktree = locate_wip(&sandbox);
    let kept = sandbox.git.kept_save(&worktree.path).unwrap();
    let note = fs::read_to_string(&kept).unwrap();
    assert!(sandbox.git.restore_saved(&worktree).unwrap().is_some());
    // The stop: the files are laid and the index is reset, and the note
    // of the save is still there.
    fs::write(&kept, note).unwrap();
    assert!(sandbox.git.restore_saved(&worktree).unwrap().is_some());
    assert!(!kept.exists());
    let mut paths = sandbox.git.uncommitted(&worktree.path).unwrap();
    paths.sort();
    assert_eq!(paths, ["README", "staged", "untracked"]);
    assert_eq!(
        fs::read_to_string(worktree.path.join("README")).unwrap(),
        "changed\n"
    );
    assert_eq!(sandbox.git.restore_saved(&worktree).unwrap(), None);
}

#[test]
fn a_save_that_conflicts_in_a_binary_file_keeps_its_bytes_beside_main() {
    let sandbox = Sandbox::new();
    sandbox.push_to_main("first", "bin", "\0base");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    assert!(worktree.path.join("bin").exists());
    sandbox.write(&worktree.path, "committed", "one\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    sandbox.write(&worktree.path, "bin", "\0save");
    sandbox.git.save_wip(&worktree).unwrap();
    let clone = sandbox.git.clones.join(REPO);
    let path = worktree.path.to_str().unwrap().to_string();
    sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
    sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
    sandbox.push_to_main("second", "bin", "\0main");
    let worktree = locate_wip(&sandbox);
    let MergeMain::Merged(_) = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("main did not merge")
    };
    assert!(sandbox.git.restore_saved(&worktree).unwrap().is_some());
    assert_eq!(fs::read(worktree.path.join("bin")).unwrap(), b"\0main");
    assert_eq!(
        fs::read(worktree.path.join("bin.yard-saved")).unwrap(),
        b"\0save"
    );
}

#[test]
fn workflow_sidecar_survives_saves_and_a_later_merge_without_workflow_access() {
    let sandbox = Sandbox::new();
    let workflow = ".github/workflows/app.yml";
    sandbox.push_to_main("first", workflow, "\0base");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "committed", "one\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    sandbox.write(&worktree.path, workflow, "\0saved bytes");
    sandbox.write(
        &worktree.path,
        ".github/yard-saved-workflows",
        "other work\n",
    );
    sandbox.git.save_wip(&worktree).unwrap();
    let clone = sandbox.git.clones.join(REPO);
    let path = worktree.path.to_str().unwrap().to_string();
    sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
    sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
    sandbox.push_to_main("second", workflow, "\0main");
    let worktree = locate_wip(&sandbox);
    assert!(matches!(
        sandbox.git.merge_main(&worktree),
        Ok(MergeMain::Merged(_))
    ));
    sandbox.git.restore_saved(&worktree).unwrap();
    let copy = ".github/yard-saved-workflows.1/app.yml.yard-saved";
    assert_eq!(
        fs::read(worktree.path.join(".github/yard-saved-workflows")).unwrap(),
        b"other work\n"
    );
    assert_eq!(
        fs::read(worktree.path.join(copy)).unwrap(),
        b"\0saved bytes"
    );
    assert!(
        !worktree
            .path
            .join(format!("{workflow}.yard-saved"))
            .exists()
    );

    // Model a remote that refuses saves containing a workflow edit.
    let hook = sandbox.root.join("remote.git/hooks/pre-receive");
    fs::write(&hook, "#!/bin/sh\nwhile read old new ref; do\n  case $ref in refs/yard/wip/*)\n    test -z \"$(git diff-tree --no-commit-id --name-only -r \"$new^\" \"$new\" -- .github/workflows/)\" || exit 1;;\n  esac\ndone\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    let save = sandbox.git.save_wip(&worktree).unwrap();
    assert_eq!(
        sandbox
            .run(&worktree.path, &["show", &format!("{}:{copy}", save.0)])
            .as_bytes(),
        b"\0saved bytes"
    );
    sandbox.push_to_main("third", "upstream", "new main\n");
    assert!(matches!(
        sandbox.git.merge_main(&worktree),
        Ok(MergeMain::Merged(_))
    ));
    let save = sandbox.git.save_wip(&worktree).unwrap();
    assert_eq!(
        sandbox
            .run(&worktree.path, &["show", &format!("{}:{copy}", save.0)])
            .as_bytes(),
        b"\0saved bytes"
    );
}

#[test]
fn a_worktree_with_no_kept_save_restores_nothing() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    assert_eq!(sandbox.git.restore_saved(&worktree).unwrap(), None);
    assert!(!sandbox.git.changed(&worktree).unwrap());
}

#[test]
fn a_save_the_pushed_head_does_not_hold_is_unused() {
    let sandbox = Sandbox::new();
    assert_eq!(sandbox.git.unused_save(REPO, TICKET, None).unwrap(), None);
    let (worktree, commit) = dirty(&sandbox);
    sandbox.git.push(&worktree, None).unwrap();
    sandbox.git.save_wip(&worktree).unwrap();
    let unused = sandbox
        .git
        .unused_save(REPO, TICKET, Some(&commit))
        .unwrap();
    let Some(save) = unused else {
        panic!("no unused save")
    };
    assert_ne!(save, commit);
    assert_eq!(
        sandbox.git.unused_save(REPO, TICKET, None).unwrap(),
        Some(save.clone())
    );
    // A head that holds the save used it.
    assert_eq!(
        sandbox.git.unused_save(REPO, TICKET, Some(&save)).unwrap(),
        None
    );
}

#[test]
fn a_binary_conflict_keeps_a_file_already_named_like_its_sidecar() {
    let sandbox = Sandbox::new();
    sandbox.push_to_main("first", "bin", "\0base");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "committed", "one\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    sandbox.write(&worktree.path, "bin", "\0save");
    sandbox.write(&worktree.path, "bin.yard-saved", "other work\n");
    sandbox.git.save_wip(&worktree).unwrap();
    let clone = sandbox.git.clones.join(REPO);
    let path = worktree.path.to_str().unwrap().to_string();
    sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
    sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
    sandbox.push_to_main("second", "bin", "\0main");
    let worktree = locate_wip(&sandbox);
    sandbox.git.merge_main(&worktree).unwrap();
    assert!(sandbox.git.restore_saved(&worktree).unwrap().is_some());
    assert_eq!(fs::read(worktree.path.join("bin")).unwrap(), b"\0main");
    assert_eq!(
        fs::read(worktree.path.join("bin.yard-saved")).unwrap(),
        b"other work\n"
    );
    assert_eq!(
        fs::read(worktree.path.join("bin.yard-saved.1")).unwrap(),
        b"\0save"
    );
}

#[test]
fn a_binary_conflict_with_a_marker_line_in_main_still_keeps_the_save() {
    let sandbox = Sandbox::new();
    sandbox.push_to_main("first", "bin", "\0base");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "committed", "one\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    sandbox.write(&worktree.path, "bin", "\0save");
    sandbox.git.save_wip(&worktree).unwrap();
    let clone = sandbox.git.clones.join(REPO);
    let path = worktree.path.to_str().unwrap().to_string();
    sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
    sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
    sandbox.push_to_main("second", "bin", "\0main\n<<<<<<< x\n");
    let worktree = locate_wip(&sandbox);
    sandbox.git.merge_main(&worktree).unwrap();
    assert!(sandbox.git.restore_saved(&worktree).unwrap().is_some());
    assert_eq!(
        fs::read(worktree.path.join("bin.yard-saved")).unwrap(),
        b"\0save"
    );
}

#[test]
fn a_binary_conflict_in_a_directory_keeps_the_save_beside_main() {
    let sandbox = Sandbox::new();
    sandbox.push_to_main("first", "dir/bin", "\0base");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "committed", "one\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    sandbox.write(&worktree.path, "dir/bin", "\0save");
    sandbox.git.save_wip(&worktree).unwrap();
    let clone = sandbox.git.clones.join(REPO);
    let path = worktree.path.to_str().unwrap().to_string();
    sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
    sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
    sandbox.push_to_main("second", "dir/bin", "\0main");
    let worktree = locate_wip(&sandbox);
    sandbox.git.merge_main(&worktree).unwrap();
    assert!(sandbox.git.restore_saved(&worktree).unwrap().is_some());
    assert_eq!(fs::read(worktree.path.join("dir/bin")).unwrap(), b"\0main");
    assert_eq!(
        fs::read(worktree.path.join("dir/bin.yard-saved")).unwrap(),
        b"\0save"
    );
}

#[test]
fn a_saved_deletion_of_a_file_main_changed_is_kept_beside_main() {
    let sandbox = Sandbox::new();
    sandbox.push_to_main("first", "gone", "base\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "committed", "one\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    fs::remove_file(worktree.path.join("gone")).unwrap();
    sandbox.git.save_wip(&worktree).unwrap();
    let clone = sandbox.git.clones.join(REPO);
    let path = worktree.path.to_str().unwrap().to_string();
    sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
    sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
    sandbox.push_to_main("second", "gone", "main change\n");
    let worktree = locate_wip(&sandbox);
    sandbox.git.merge_main(&worktree).unwrap();
    assert!(sandbox.git.restore_saved(&worktree).unwrap().is_some());
    assert_eq!(
        fs::read(worktree.path.join("gone")).unwrap(),
        b"main change\n"
    );
    assert!(worktree.path.join("gone.yard-saved-deleted").exists());
}

#[test]
fn merge_repair_avoids_workflow_sidecar_added_by_main() {
    let sandbox = Sandbox::new();
    let workflow = ".github/workflows/app.yml";
    let sidecar = ".github/yard-saved-workflows/app.yml.yard-saved";
    sandbox.push_to_main("first", workflow, "base\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, workflow, "branch\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    sandbox.write(&worktree.path, workflow, "saved\n");
    sandbox.git.save_wip(&worktree).unwrap();
    let clone = sandbox.git.clones.join(REPO);
    let path = worktree.path.to_str().unwrap().to_string();
    sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
    sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
    sandbox.push_to_main("sidecar", sidecar, "main sidecar\n");
    sandbox.push_to_main("second", workflow, "main\n");
    let worktree = locate_wip(&sandbox);
    assert!(matches!(
        sandbox.git.merge_main(&worktree),
        Ok(MergeMain::Conflict { .. })
    ));
    sandbox.git.restore_saved(&worktree).unwrap();
    assert_eq!(
        fs::read(worktree.path.join(sidecar)).unwrap(),
        b"main sidecar\n"
    );
    assert_eq!(
        fs::read(
            worktree
                .path
                .join(".github/yard-saved-workflows.1/app.yml.yard-saved")
        )
        .unwrap(),
        b"saved\n"
    );
}

#[test]
fn worker_git_compares_commits_against_main_in_yardds_clone() {
    let sandbox = Sandbox::new();
    let base = sandbox.remote_head("refs/heads/main");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "branch-only", "work\n");
    let branch = sandbox.git.commit(&worktree, "t-7: work").unwrap();
    let remote = crate::ports::git::remote::RemoteGit {
        workers: std::sync::Arc::new(crate::ports::job_runner::remote::Workers::default()),
        host: "worker".to_string(),
        main: "main".to_string(),
        lane_token: crate::ports::job_runner::remote::no_lane_token(),
        reopens: std::sync::Arc::new(|_| Ok(0)),
        home: LiveGit::new(sandbox.root.join("clones"), sandbox.root.join("worktrees")),
    };
    assert!(remote.commit_on_base(REPO, &base).unwrap());
    assert!(!remote.commit_on_base(REPO, &branch.0).unwrap());
}

#[test]
fn merge_repair_avoids_workflow_sidecar_directory_file_added_by_main() {
    let sandbox = Sandbox::new();
    let workflow = ".github/workflows/app.yml";
    let occupied = ".github/yard-saved-workflows";
    sandbox.push_to_main("first", workflow, "base\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, workflow, "branch\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    sandbox.write(&worktree.path, workflow, "saved\n");
    sandbox.git.save_wip(&worktree).unwrap();
    let clone = sandbox.git.clones.join(REPO);
    let path = worktree.path.to_str().unwrap().to_string();
    sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
    sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
    sandbox.push_to_main("occupied", occupied, "main file\n");
    sandbox.push_to_main("second", workflow, "main\n");
    let worktree = locate_wip(&sandbox);
    assert!(matches!(
        sandbox.git.merge_main(&worktree),
        Ok(MergeMain::Conflict { .. })
    ));
    sandbox.git.restore_saved(&worktree).unwrap();
    assert_eq!(
        fs::read(worktree.path.join(occupied)).unwrap(),
        b"main file\n"
    );
    assert_eq!(
        fs::read(
            worktree
                .path
                .join(".github/yard-saved-workflows.1/app.yml.yard-saved")
        )
        .unwrap(),
        b"saved\n"
    );
}

#[test]
fn workflow_sidecar_during_merge_repair_stays_outside_workflows() {
    let sandbox = Sandbox::new();
    let workflow = ".github/workflows/app.yml";
    sandbox.push_to_main("first", workflow, "base\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, workflow, "branch\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    sandbox.write(&worktree.path, workflow, "saved\n");
    sandbox.git.save_wip(&worktree).unwrap();
    let clone = sandbox.git.clones.join(REPO);
    let path = worktree.path.to_str().unwrap().to_string();
    sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
    sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
    sandbox.push_to_main("second", workflow, "main\n");
    let worktree = locate_wip(&sandbox);
    assert!(matches!(
        sandbox.git.merge_main(&worktree),
        Ok(MergeMain::Conflict { .. })
    ));
    sandbox.git.restore_saved(&worktree).unwrap();
    assert_eq!(
        fs::read(
            worktree
                .path
                .join(".github/yard-saved-workflows/app.yml.yard-saved")
        )
        .unwrap(),
        b"saved\n"
    );
    assert!(
        !worktree
            .path
            .join(format!("{workflow}.yard-saved"))
            .exists()
    );
}

#[test]
fn a_save_is_laid_beside_a_merge_a_repair_job_resolves() {
    let sandbox = Sandbox::new();
    sandbox.push_to_main("first", "c", "base\n");
    sandbox.push_to_main("first-other", "other", "base\n");
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "c", "branch\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    sandbox.write(&worktree.path, "c", "saved\n");
    sandbox.write(&worktree.path, "other", "saved other\n");
    sandbox.git.save_wip(&worktree).unwrap();
    let clone = sandbox.git.clones.join(REPO);
    let path = worktree.path.to_str().unwrap().to_string();
    sandbox.run(&clone, &["worktree", "remove", "--force", &path]);
    sandbox.run(&clone, &["branch", "-D", "yard/t-7"]);
    sandbox.push_to_main("second", "c", "main\n");
    let worktree = locate_wip(&sandbox);
    let MergeMain::Conflict { .. } = sandbox.git.merge_main(&worktree).unwrap() else {
        panic!("expected a conflict")
    };
    assert!(sandbox.git.restore_saved(&worktree).unwrap().is_some());
    // What the merge left alone takes the saved file; what it touched keeps
    // the merge's, with the saved file beside it.
    assert_eq!(
        fs::read(worktree.path.join("other")).unwrap(),
        b"saved other\n"
    );
    assert_eq!(
        fs::read(worktree.path.join("c.yard-saved")).unwrap(),
        b"saved\n"
    );
    assert!(sandbox.git.pending_save(&worktree.path).unwrap().is_none());
}
