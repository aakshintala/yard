//! Saved work, imported branches, workflows and closed tickets.

use super::*;

/// A second host: its own clones and worktrees, cloned from the same
/// remote.
fn other_host(sandbox: &Sandbox) -> LiveGit {
    let git = LiveGit::new(
        sandbox.root.join("clones-b"),
        sandbox.root.join("worktrees-b"),
    );
    let clone = git.clones.join(REPO);
    fs::create_dir_all(clone.parent().unwrap()).unwrap();
    sandbox.clone_to(&clone);
    git
}

/// parks.md section 3: a clean worktree's save pushes its head to the
/// wip ref, and the branch is not pushed.
#[test]
fn a_clean_save_pushes_the_head_to_the_wip_ref_and_not_the_branch() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "work", "one\n");
    let head = sandbox.git.commit(&worktree, "t-7: work").unwrap();
    assert_eq!(sandbox.git.save_wip(&worktree).unwrap(), head);
    assert_eq!(sandbox.remote_head("refs/yard/wip/yard/t-7"), head.0);
    let remote = sandbox.root.join("remote.git");
    let branches = sandbox.run(&remote, &["branch", "--list", "yard/t-7"]);
    assert_eq!(branches, "");
}

/// The saved head goes to the named branch; a branch that holds it as
/// its head is left alone, and one that has moved past it is not moved
/// back and not reported as holding it.
#[test]
fn a_saved_head_goes_to_its_branch_and_a_branch_past_it_is_refused() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "work", "one\n");
    let head = sandbox.git.commit(&worktree, "t-7: work").unwrap();
    let saved = sandbox.git.save_wip(&worktree).unwrap();
    assert_eq!(saved, head);

    assert!(
        sandbox
            .git
            .push_saved(REPO, TICKET, &saved, "fix/out")
            .unwrap()
    );
    assert_eq!(sandbox.remote_head("fix/out"), saved.0);
    assert!(
        !sandbox
            .git
            .push_saved(REPO, TICKET, &saved, "fix/out")
            .unwrap()
    );

    // Someone pushes on top of it.
    sandbox.write(&worktree.path, "more", "two\n");
    let past = sandbox.git.commit(&worktree, "t-7: more").unwrap();
    sandbox.run(
        &worktree.path,
        &["push", "origin", "HEAD:refs/heads/fix/out"],
    );
    let error = sandbox
        .git
        .push_saved(REPO, TICKET, &saved, "fix/out")
        .unwrap_err()
        .to_string();
    assert!(error.contains("moved past the saved head"), "{error}");
    assert_eq!(sandbox.remote_head("fix/out"), past.0);
}

/// A kept workflow save already on the branch needs no wip ref or push.
#[test]
fn a_kept_save_already_on_the_branch_needs_no_wip_ref() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(
        &worktree.path,
        ".github/workflows/check.yml",
        "name: check\n",
    );
    let saved = sandbox
        .git
        .keep_refused_save(REPO, TICKET, &worktree)
        .unwrap();
    sandbox.run(
        &worktree.path,
        &["push", "origin", &format!("{}:refs/heads/fix/out", saved.0)],
    );
    assert!(
        !sandbox
            .git
            .push_saved(REPO, TICKET, &saved, "fix/out")
            .unwrap()
    );
}

/// A kept save is refused before the remote branch is created; after a
/// grant holder pushes that exact commit it can be handed back unchanged.
#[test]
fn a_kept_workflow_save_names_the_manual_push_before_writing() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(
        &worktree.path,
        ".github/workflows/check.yml",
        "name: check\n",
    );
    let saved = sandbox
        .git
        .keep_refused_save(REPO, TICKET, &worktree)
        .unwrap();
    let error = sandbox
        .git
        .push_saved(REPO, TICKET, &saved, "fix/out")
        .unwrap_err()
        .to_string();
    for expected in [
        TICKET.to_string(),
        saved.0.clone(),
        "fix/out".into(),
        ".github/workflows/check.yml".into(),
        "holder of the workflows grant, else the owner".into(),
        "unforced".into(),
    ] {
        assert!(error.contains(&expected), "{error}");
    }
    let remote = sandbox.root.join("remote.git");
    assert!(
        sandbox
            .run(&remote, &["for-each-ref", "refs/heads/fix/out"])
            .is_empty()
    );
    sandbox.run(
        &worktree.path,
        &["push", "origin", &format!("{}:refs/heads/fix/out", saved.0)],
    );
    assert!(
        !sandbox
            .git
            .push_saved(REPO, TICKET, &saved, "fix/out")
            .unwrap()
    );
}

/// A stale wip ref must never replace the newest kept work. Workflows
/// already on the destination branch (or inherited from main) need no grant.
#[test]
fn a_kept_save_with_no_workflow_change_left_uses_the_kept_ref_not_stale_wip() {
    for (workflow_on_branch, stale_wip) in
        [(false, false), (true, false), (false, true), (true, true)]
    {
        let sandbox = Sandbox::new();
        if !workflow_on_branch {
            sandbox.push_to_main("workflow", ".github/workflows/check.yml", "name: check\n");
        }
        let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
        let stale = stale_wip.then(|| sandbox.git.save_wip(&worktree).unwrap());
        if workflow_on_branch {
            sandbox.write(
                &worktree.path,
                ".github/workflows/check.yml",
                "name: check\n",
            );
            sandbox.git.commit(&worktree, "t-7: workflow").unwrap();
            sandbox.run(
                &worktree.path,
                &["push", "origin", "HEAD:refs/heads/fix/out"],
            );
        }
        sandbox.write(&worktree.path, "new-work", "latest work\n");
        let saved = sandbox
            .git
            .keep_refused_save(REPO, TICKET, &worktree)
            .unwrap();
        assert_ne!(Some(&saved), stale.as_ref());
        assert!(
            sandbox
                .git
                .push_saved(REPO, TICKET, &saved, "fix/out")
                .unwrap()
        );
        assert_eq!(sandbox.remote_head("fix/out"), saved.0);
        if let Some(stale) = stale {
            assert_eq!(sandbox.remote_head("refs/yard/wip/yard/t-7"), stale.0);
        } else {
            assert!(
                sandbox
                    .run(
                        &sandbox.root.join("remote.git"),
                        &["for-each-ref", "refs/yard/wip/"]
                    )
                    .is_empty()
            );
        }
    }
}

/// A dirty worktree's save is one commit on the head holding its files,
/// untracked included and ignored left out; the worktree, its index and
/// the branch do not move. A fresh worktree on another host starts at
/// the head with those files uncommitted.
#[test]
fn a_dirty_save_leaves_the_worktree_and_another_host_starts_with_the_files_uncommitted() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let path = &worktree.path;
    sandbox.write(path, ".gitignore", "target/\n");
    sandbox.write(path, "kept", "kept\n");
    let head = sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.write(path, "README", "changed\n");
    sandbox.write(path, "new", "new\n");
    sandbox.write(path, "target/out", "build output\n");
    fs::remove_file(path.join("kept")).unwrap();
    sandbox.run(path, &["add", "README"]);
    let status = sandbox.run(path, &["status", "--porcelain"]);

    let saved = sandbox.git.save_wip(&worktree).unwrap();
    assert_ne!(saved, head);
    assert_eq!(sandbox.git.head(path).unwrap(), head);
    assert_eq!(sandbox.run(path, &["status", "--porcelain"]), status);
    assert_eq!(sandbox.remote_head("refs/yard/wip/yard/t-7"), saved.0);
    assert_eq!(
        sandbox.run(path, &["rev-parse", &format!("{}^", saved.0)]),
        head.0
    );
    let files = sandbox.run(path, &["ls-tree", "--name-only", "-r", &saved.0]);
    assert_eq!(
        files.lines().collect::<Vec<_>>(),
        [".gitignore", "README", "new"]
    );

    // The branch was pushed once at the push step; the other host starts there.
    sandbox.git.push(&worktree, None).unwrap();
    let other = other_host(&sandbox);
    let moved = other.worktree(REPO, TICKET).unwrap();
    let there = &moved.path;
    assert_eq!(other.head(there).unwrap(), head);
    assert_eq!(
        fs::read_to_string(there.join("README")).unwrap(),
        "changed\n"
    );
    assert_eq!(fs::read_to_string(there.join("new")).unwrap(), "new\n");
    assert!(!there.join("kept").exists());
    assert!(!there.join("target").exists());
    assert_eq!(sandbox.run(there, &["diff", "--cached", "--name-only"]), "");
    let status = sandbox.run(there, &["status", "--porcelain"]);
    let mut lines: Vec<_> = status.lines().map(str::trim).collect();
    lines.sort();
    assert_eq!(lines, ["?? new", "D kept", "M README"]);
}

/// A saved head that does not descend from the branch's pushed head is
/// not used: the other host starts from the branch.
#[test]
fn a_saved_head_not_descending_from_the_branch_is_not_used() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "work", "one\n");
    let old = sandbox.git.commit(&worktree, "t-7: one").unwrap();
    sandbox.git.save_wip(&worktree).unwrap();
    sandbox.write(&worktree.path, "work", "two\n");
    sandbox.git.commit(&worktree, "t-7: two").unwrap();
    // Someone resets the remote branch to a commit off the saved line.
    sandbox.git.reset(&worktree, &old).unwrap();
    sandbox.write(&worktree.path, "other", "x\n");
    let pushed = sandbox.git.commit(&worktree, "t-7: other").unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    let remote = sandbox.root.join("remote.git");
    let line = sandbox.run(&remote, &["rev-parse", "refs/yard/wip/yard/t-7"]);
    assert_eq!(line, old.0);
    // Saved `old` is an ancestor of the branch, not a descendant: used
    // only when it descends, so the branch wins.
    let other = other_host(&sandbox);
    let moved = other.worktree(REPO, TICKET).unwrap();
    assert_eq!(other.head(&moved.path).unwrap(), pushed);
}

/// An ordinary commit whose subject is the one a save carries is not a
/// save: the other host starts at it, with its files committed.
#[test]
fn a_real_commit_with_the_save_subject_is_not_taken_for_a_save() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "work", "one\n");
    let real = sandbox
        .git
        .commit(&worktree, crate::ports::git::WIP_SUBJECT)
        .unwrap();
    sandbox.git.save_wip(&worktree).unwrap();
    let other = other_host(&sandbox);
    let moved = other.worktree(REPO, TICKET).unwrap();
    assert_eq!(other.head(&moved.path).unwrap(), real);
    assert_eq!(sandbox.run(&moved.path, &["status", "--porcelain"]), "");
}

/// The wip ref is deleted with the branch.
#[test]
fn deleting_the_branch_deletes_its_wip_ref() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "work", "one\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    sandbox.git.save_wip(&worktree).unwrap();
    sandbox.git.delete_branch(REPO, TICKET, None).unwrap();
    let remote = sandbox.root.join("remote.git");
    let refs = sandbox.run(&remote, &["for-each-ref", "--format=%(refname)"]);
    assert_eq!(refs, "refs/heads/main");
}

/// A branch on the remote for the ticket to work on, as another checkout
/// pushed it.
fn imported_branch(sandbox: &Sandbox, name: &str) {
    let other = sandbox.checkout("importer");
    sandbox.run(&other, &["checkout", "--quiet", "-b", name]);
    sandbox.write(&other, "old", "work\n");
    sandbox.run(&other, &["add", "old"]);
    sandbox.run(&other, &["commit", "--quiet", "-m", "old work"]);
    sandbox.run(&other, &["push", "--quiet", "origin", name]);
}

/// A ticket on an imported branch has its saved head and files restored
/// on another host, though `worktree_on` makes the local branch before
/// the worktree is added; and deleting the branch deletes the ref the
/// saves went to, which is named for the ticket's branch, not the
/// imported one.
#[test]
fn an_imported_branch_ticket_restores_saved_work_and_deletes_the_ref_it_saved_to() {
    let sandbox = Sandbox::new();
    imported_branch(&sandbox, "fix/thing");
    let worktree = sandbox
        .git
        .worktree_on(REPO, TICKET, "fix/thing")
        .unwrap()
        .unwrap();
    sandbox.write(&worktree.path, "built", "one\n");
    let head = sandbox.git.commit(&worktree, "t-7: built").unwrap();
    sandbox.write(&worktree.path, "dirty", "two\n");
    sandbox.git.save_wip(&worktree).unwrap();

    let other = other_host(&sandbox);
    let moved = other
        .worktree_on(REPO, TICKET, "fix/thing")
        .unwrap()
        .unwrap();
    assert_eq!(other.head(&moved.path).unwrap(), head);
    assert_eq!(
        fs::read_to_string(moved.path.join("dirty")).unwrap(),
        "two\n"
    );
    assert_eq!(
        sandbox.run(&moved.path, &["status", "--porcelain"]),
        "?? dirty"
    );
    // The branch still pushes to the imported one.
    assert_eq!(other.push(&moved, None).unwrap(), head);
    assert_eq!(sandbox.remote_head("fix/thing"), head.0);

    sandbox
        .git
        .delete_branch(REPO, TICKET, Some("fix/thing"))
        .unwrap();
    let remote = sandbox.root.join("remote.git");
    let refs = sandbox.run(&remote, &["for-each-ref", "--format=%(refname)"]);
    assert_eq!(refs, "refs/heads/main");
}

/// A saved head that does not descend from the imported branch's head is
/// not used by a worktree on it.
#[test]
fn a_saved_head_off_the_imported_branch_is_not_used() {
    let sandbox = Sandbox::new();
    imported_branch(&sandbox, "fix/thing");
    let worktree = sandbox
        .git
        .worktree_on(REPO, TICKET, "fix/thing")
        .unwrap()
        .unwrap();
    // The branch moves on after the save, as someone's push.
    sandbox.write(&worktree.path, "mine", "x\n");
    sandbox.git.commit(&worktree, "t-7: mine").unwrap();
    sandbox.git.save_wip(&worktree).unwrap();
    let other = sandbox.checkout("mover");
    sandbox.run(&other, &["checkout", "--quiet", "fix/thing"]);
    sandbox.write(&other, "theirs", "y\n");
    sandbox.run(&other, &["add", "theirs"]);
    sandbox.run(&other, &["commit", "--quiet", "-m", "theirs"]);
    sandbox.run(&other, &["push", "--quiet", "origin", "fix/thing"]);

    let b = other_host(&sandbox);
    let moved = b.worktree_on(REPO, TICKET, "fix/thing").unwrap().unwrap();
    assert_eq!(
        b.head(&moved.path).unwrap().0,
        sandbox.remote_head("fix/thing")
    );
    assert!(!moved.path.join("mine").exists());
}

/// A job may force-add a file `.gitignore` covers and then fail: the save
/// keeps the staged file, which `add --all` alone would leave out.
#[test]
fn a_save_keeps_a_force_added_ignored_file() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let path = &worktree.path;
    sandbox.write(path, ".gitignore", "secret.txt\n");
    sandbox.git.commit(&worktree, "t-7: ignore").unwrap();
    sandbox.write(path, "secret.txt", "kept\n");
    sandbox.run(path, &["add", "--force", "secret.txt"]);
    let status = sandbox.run(path, &["status", "--porcelain"]);

    let saved = sandbox.git.save_wip(&worktree).unwrap();
    let files = sandbox.run(path, &["ls-tree", "--name-only", "-r", &saved.0]);
    assert!(files.lines().any(|file| file == "secret.txt"), "{files}");
    assert_eq!(sandbox.run(path, &["status", "--porcelain"]), status);
}

/// A pass that died after the worktree was added and before the saved
/// files were laid over it leaves a half-made worktree beside the real
/// path, not at it: the next attempt makes it again, with the files.
#[test]
fn a_restore_a_crash_cut_short_is_made_again_with_the_saved_files() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "built", "one\n");
    let head = sandbox.git.commit(&worktree, "t-7: built").unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    sandbox.write(&worktree.path, "dirty", "two\n");
    sandbox.git.save_wip(&worktree).unwrap();

    let other = other_host(&sandbox);
    let clone = other.clones.join(REPO);
    let real = other.located(Path::new(REPO), TICKET);
    let staging = super::super::restoring(&real.path);
    sandbox.run(&clone, &["fetch", "--quiet", "origin"]);
    fs::create_dir_all(staging.parent().unwrap()).unwrap();
    sandbox.run(
        &clone,
        &[
            "worktree",
            "add",
            "-b",
            "yard/t-7",
            staging.to_str().unwrap(),
            "origin/yard/t-7",
        ],
    );
    assert!(!real.path.exists());

    let moved = other.worktree(REPO, TICKET).unwrap();
    assert_eq!(other.head(&moved.path).unwrap(), head);
    assert_eq!(
        fs::read_to_string(moved.path.join("dirty")).unwrap(),
        "two\n"
    );
    assert!(!staging.exists());
}

/// `workflows` reads each workflow file at the head, committed ones only.
#[test]
fn workflows_are_the_workflow_files_at_the_head() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    assert_eq!(
        sandbox.git.workflows(&worktree).unwrap(),
        Vec::<String>::new()
    );
    sandbox.write(&worktree.path, ".github/workflows/b.yml", "on: push\n");
    sandbox.write(
        &worktree.path,
        ".github/workflows/a.yml",
        "on: pull_request\n",
    );
    sandbox.git.commit(&worktree, "t-7: ci").unwrap();
    sandbox.write(&worktree.path, ".github/workflows/c.yml", "uncommitted\n");
    let texts = sandbox.git.workflows(&worktree).unwrap();
    let texts: Vec<_> = texts.iter().map(|text| text.trim()).collect();
    assert_eq!(texts, ["on: pull_request", "on: push"]);
}

/// The push compare measures the head against main as fetched now, not
/// as the clone last saw it: a branch that merged a main whose workflow
/// changed, with the clone's `origin/main` from before that change, holds
/// no workflow edit of its own; one that then edits the workflow does.
#[test]
fn a_merge_of_a_main_the_clone_had_not_fetched_is_no_workflow_edit() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let path = &worktree.path;
    sandbox.write(path, "work", "one\n");
    sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.git.push(&worktree, None).unwrap();
    sandbox.push_to_main("other", ".github/workflows/ci.yml", "on: push\n");
    // Merged by URL, so the clone's `origin/main` stays at the seed.
    let remote = sandbox.root.join("remote.git");
    sandbox.run(
        path,
        &["fetch", "--quiet", remote.to_str().unwrap(), "main"],
    );
    sandbox.run(path, &["merge", "--quiet", "--no-edit", "FETCH_HEAD"]);
    let stale = sandbox.run(path, &["rev-parse", "refs/remotes/origin/main"]);
    assert_ne!(stale, sandbox.remote_head("main"));

    let read = sandbox.git.workflow_files(&worktree).unwrap();
    assert_eq!(read.files.len(), 1);
    assert_eq!(read.files[0].base.as_deref(), Some("on: push\n"));
    assert_eq!(
        crate::conductor::workflow_edits(&read.files),
        crate::conductor::WorkflowEdits::default()
    );

    sandbox.write(path, ".github/workflows/ci.yml", "on: pull_request\n");
    sandbox.git.commit(&worktree, "t-7: ci").unwrap();
    let read = sandbox.git.workflow_files(&worktree).unwrap();
    let edits = crate::conductor::workflow_edits(&read.files);
    assert_eq!(edits.paths, [".github/workflows/ci.yml"]);
}

/// A workflow main changed after the branch forked, and the branch did
/// not, is `behind`: GitHub refuses to create the branch without
/// `workflows`. A file the branch edits is not, and a merge of main
/// leaves nothing behind (t-1170).
#[test]
fn a_workflow_only_main_changed_after_the_fork_is_behind() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let path = &worktree.path;
    sandbox.write(path, ".github/workflows/own.yml", "on: push\n");
    sandbox.git.commit(&worktree, "t-7: own ci").unwrap();
    sandbox.push_to_main("other", ".github/workflows/app.yml", "on: push\n");

    let read = sandbox.git.workflow_files(&worktree).unwrap();
    assert_eq!(read.remote, None);
    assert_eq!(read.behind, [".github/workflows/app.yml"]);
    assert_eq!(
        crate::conductor::workflow_edits(&read.files).paths,
        [".github/workflows/own.yml"]
    );

    sandbox.run(path, &["merge", "--quiet", "--no-edit", "origin/main"]);
    let read = sandbox.git.workflow_files(&worktree).unwrap();
    assert_eq!(read.behind, Vec::<String>::new());
}

/// The close's compare reads `refs/yard/closed/<ticket>`, the ref the
/// save updates, not the push branch (parks.md section 3b).
#[test]
fn the_close_compares_against_the_closed_ref_not_the_branch() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(
        &worktree.path,
        ".github/workflows/a.yml",
        "on: push\njobs: {}\n",
    );
    sandbox.git.commit(&worktree, "t-7: ci").unwrap();
    // The branch holds the workflow; the closed ref does not exist.
    sandbox.git.push(&worktree, None).unwrap();
    let compared = sandbox.git.closed_workflows(REPO, TICKET).unwrap().unwrap();
    assert_eq!(compared.files.len(), 1);
    assert_eq!(compared.files[0].remote, None);
    // Once the closed ref holds it, the compare sees it there.
    let remote = sandbox.root.join("remote.git");
    let head = sandbox.git.current_head(&worktree).unwrap();
    sandbox.run(&remote, &["update-ref", "refs/yard/closed/t-7", &head.0]);
    let compared = sandbox.git.closed_workflows(REPO, TICKET).unwrap().unwrap();
    assert!(compared.files[0].remote.is_some());
}

/// A bundle of a recorded commit is that commit, though the worktree
/// has since changed.
#[test]
fn a_recorded_commit_is_bundled_though_the_worktree_changed() {
    let sandbox = Sandbox::new();
    let (_, _) = dirty(&sandbox);
    let held = sandbox.git.closed_commit_for_test(REPO, TICKET);
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, "untracked", "changed again\n");
    let bundled = sandbox
        .git
        .bundle_with(
            REPO,
            TICKET,
            crate::ports::git::live::bundle::Outgoing::Commit(held.clone()),
            true,
            false,
        )
        .unwrap()
        .unwrap();
    assert_eq!(bundled.commit, held);
    assert!(bundled.bundle.is_some());
}

/// t-918: a saved head beside the remote branch's head, both merges of main
/// into the same commit, is pushed as a merge, as `push_commit` does, not
/// refused; and sent again once pushed, it is already there, not an error.
#[test]
fn a_saved_head_beside_the_remote_branch_is_pushed_as_a_merge() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    let path = &worktree.path;
    sandbox.write(path, "work", "one\n");
    let base = sandbox.git.commit(&worktree, "t-7: work").unwrap();
    let merge_main = |name: &str, file: &str| {
        sandbox.push_to_main(name, file, "x\n");
        sandbox.run(path, &["fetch", "--quiet", "origin", "main"]);
        sandbox.run(path, &["merge", "--quiet", "--no-edit", "FETCH_HEAD"]);
        sandbox.run(path, &["rev-parse", "HEAD"])
    };
    let saved_head = merge_main("one", "m1");
    let saved = sandbox.git.save_wip(&worktree).unwrap();
    assert_eq!(saved.0, saved_head.trim());
    // A sibling merge of main lands on the remote branch.
    sandbox.run(path, &["checkout", "--quiet", "--detach", &base.0]);
    let sibling = merge_main("two", "m2");
    sandbox.run(path, &["push", "origin", "HEAD:refs/heads/fix/out"]);
    assert!(
        sandbox
            .git
            .push_saved(REPO, TICKET, &saved, "fix/out")
            .unwrap()
    );
    // The branch's new head merges the sibling and the saved head.
    sandbox.run(path, &["fetch", "--quiet", "origin", "fix/out"]);
    let parents = sandbox.run(path, &["rev-list", "--parents", "-n1", "FETCH_HEAD"]);
    let parents: Vec<&str> = parents.split_whitespace().skip(1).collect();
    assert_eq!(parents, [sibling.trim(), saved.0.as_str()]);
    // A repeat, as after a failed record, finds it pushed.
    assert!(
        !sandbox
            .git
            .push_saved(REPO, TICKET, &saved, "fix/out")
            .unwrap()
    );
}
