//! The scratch checkout a host check runs in: apart from the ticket's own
//! worktree (t-917).

use super::*;

#[test]
fn a_scratch_checkout_leaves_the_ticket_worktree_and_its_unpublished_work_alone() {
    let sandbox = Sandbox::new();
    let (worktree, _) = dirty(&sandbox);
    let pushed = sandbox.git.push(&worktree, None).unwrap();
    // A commit not yet pushed, and files not yet committed.
    sandbox.write(&worktree.path, "local", "unpublished\n");
    let local = sandbox.git.commit(&worktree, "t-7: local").unwrap();
    sandbox.write(&worktree.path, "untracked2", "more\n");
    let status = sandbox.run(&worktree.path, &["status", "--porcelain"]);

    let scratch = sandbox
        .git
        .scratch_checkout(REPO, TICKET, &pushed)
        .unwrap()
        .expect("the remote has the commit");

    assert_ne!(scratch.path, worktree.path);
    assert_ne!(scratch.branch, worktree.branch);
    assert_eq!(sandbox.run(&scratch.path, &["rev-parse", "HEAD"]), pushed.0);
    assert!(!scratch.path.join("local").exists());
    // The ticket's worktree: same branch head, same files, same status.
    assert_eq!(sandbox.run(&worktree.path, &["rev-parse", "HEAD"]), local.0);
    assert_eq!(
        sandbox.run(&worktree.path, &["status", "--porcelain"]),
        status
    );
    assert!(worktree.path.join("local").exists());

    // Again: the scratch is moved to the new commit, files a check wrote in
    // it are cleaned, and the ticket's worktree is still untouched.
    sandbox.write(&scratch.path, "build-output", "x\n");
    let again = sandbox
        .git
        .scratch_checkout(REPO, TICKET, &pushed)
        .unwrap()
        .unwrap();
    assert_eq!(again.path, scratch.path);
    assert!(!scratch.path.join("build-output").exists());
    assert_eq!(sandbox.run(&worktree.path, &["rev-parse", "HEAD"]), local.0);

    // A commit the remote does not have is no checkout.
    let missing = CommitSha("0123456789abcdef0123456789abcdef01234567".to_string());
    assert!(
        sandbox
            .git
            .scratch_checkout(REPO, TICKET, &missing)
            .unwrap()
            .is_none()
    );

    // Removing the ticket's worktree removes the scratch too.
    sandbox.git.remove_worktree(REPO, TICKET).unwrap();
    assert!(!scratch.path.exists());
    // And git no longer lists it as a worktree of the clone.
    let clone = sandbox.git.clones.join(REPO);
    let listed = sandbox.run(&clone, &["worktree", "list", "--porcelain"]);
    assert!(
        !listed.contains(&*scratch.path.to_string_lossy()),
        "{listed}"
    );
}

#[test]
fn orphaned_scratch_paths_are_replaced_without_touching_their_surroundings() {
    let sandbox = Sandbox::new();
    let (worktree, _) = dirty(&sandbox);
    let pushed = sandbox.git.push(&worktree, None).unwrap();
    let path = sandbox.git.scratch_located(Path::new(REPO), TICKET).path;
    let outside = sandbox.root.join("outside");
    sandbox.write(&outside, "keep", "important\n");

    // An abandoned directory, including a link inside it, is not a worktree.
    sandbox.write(&path, "leftover", "old\n");
    std::os::unix::fs::symlink(&outside, path.join("link")).unwrap();
    let scratch = sandbox
        .git
        .scratch_checkout(REPO, TICKET, &pushed)
        .unwrap()
        .unwrap();
    assert_eq!(sandbox.run(&scratch.path, &["rev-parse", "HEAD"]), pushed.0);
    assert!(!path.join("leftover").exists());
    assert_eq!(
        fs::read_to_string(outside.join("keep")).unwrap(),
        "important\n"
    );

    sandbox.git.remove_scratch_checkout(REPO, TICKET).unwrap();
    // Even a symlink at the path itself must not redirect cleanup or checkout.
    std::os::unix::fs::symlink(&outside, &path).unwrap();
    let scratch = sandbox
        .git
        .scratch_checkout(REPO, TICKET, &pushed)
        .unwrap()
        .unwrap();
    assert!(
        !fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(sandbox.run(&scratch.path, &["rev-parse", "HEAD"]), pushed.0);
    assert_eq!(
        fs::read_to_string(outside.join("keep")).unwrap(),
        "important\n"
    );
    assert!(worktree.path.exists());
}

/// A returned ticket's scratch checkout goes alone: its own worktree, with
/// its unpublished work, stays (t-1065).
#[test]
fn scratch_checkout_refuses_a_failed_fetch_before_making_a_worktree() {
    let sandbox = Sandbox::new();
    let (worktree, _) = dirty(&sandbox);
    let head = sandbox.git.push(&worktree, None).unwrap();
    let clone = sandbox.git.clones.join(REPO);
    sandbox.run(
        &clone,
        &[
            "remote",
            "set-url",
            "origin",
            "/nonexistent-yard-scratch-remote",
        ],
    );
    let error = sandbox
        .git
        .scratch_checkout(REPO, TICKET, &head)
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("cannot fetch example/widgets before scratch checkout"),
        "{error}"
    );
    let listed = sandbox.run(&clone, &["worktree", "list", "--porcelain"]);
    assert!(!listed.contains(&format!("{}-check", TICKET)));
}

#[test]
fn removing_only_the_scratch_checkout_keeps_the_ticket_worktree() {
    let sandbox = Sandbox::new();
    let (worktree, _) = dirty(&sandbox);
    let pushed = sandbox.git.push(&worktree, None).unwrap();
    let scratch = sandbox
        .git
        .scratch_checkout(REPO, TICKET, &pushed)
        .unwrap()
        .unwrap();

    sandbox.git.remove_scratch_checkout(REPO, TICKET).unwrap();

    assert!(!scratch.path.exists());
    assert!(worktree.path.exists());
    let clone = sandbox.git.clones.join(REPO);
    let listed = sandbox.run(&clone, &["worktree", "list", "--porcelain"]);
    assert!(
        !listed.contains(&*scratch.path.to_string_lossy()),
        "{listed}"
    );
    assert!(
        listed.contains(&*worktree.path.to_string_lossy()),
        "{listed}"
    );
    // None standing is removed with success.
    sandbox.git.remove_scratch_checkout(REPO, TICKET).unwrap();
}
