//! A fresh worktree and clearing its build.

use super::*;

#[test]
fn a_fresh_worktree_is_on_the_ticket_branch_at_main() {
    let sandbox = Sandbox::new();
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    assert_eq!(
        worktree,
        Worktree {
            path: sandbox.git.worktrees.join("example/widgets/t-7"),
            branch: "yard/t-7".to_string(),
        }
    );
    let path = &worktree.path;
    assert_eq!(
        sandbox.run(path, &["symbolic-ref", "--short", "HEAD"]),
        "yard/t-7"
    );
    assert_eq!(
        sandbox.run(path, &["rev-parse", "HEAD"]),
        sandbox.remote_head("main")
    );
    assert!(path.join("README").exists());
}

/// Only a listed directory cargo tagged, with nothing tracked under it,
/// goes; an unlisted one, an untagged one, one holding a tracked file
/// and a symlink stay, each skipped with why, and a missing one is left
/// out. A missing worktree clears nothing.
#[test]
fn clearing_the_build_removes_only_listed_tagged_untracked_directories() {
    let sandbox = Sandbox::new();
    let list = |paths: &[&str]| paths.iter().map(|p| p.to_string()).collect::<Vec<_>>();
    assert_eq!(
        sandbox
            .git
            .clear_build(REPO, TICKET, Some(&list(&["target"])))
            .unwrap(),
        []
    );
    let path = sandbox.git.worktree(REPO, TICKET).unwrap().path;
    let outside = sandbox.root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("CACHEDIR.TAG"), "Signature").unwrap();
    for build in ["target", "crate/target", "tracked"] {
        std::fs::create_dir_all(path.join(build).join("debug")).unwrap();
        std::fs::write(path.join(build).join("CACHEDIR.TAG"), "Signature").unwrap();
        std::fs::write(path.join(build).join("debug/out"), "built").unwrap();
    }
    sandbox.run(&path, &["add", "-f", "tracked/debug/out"]);
    std::fs::create_dir_all(path.join("src/target")).unwrap();
    std::fs::write(path.join("src/target/mod.rs"), "source").unwrap();
    std::os::unix::fs::symlink(&outside, path.join("linked")).unwrap();
    // A symlinked parent, and a name git would read as a glob.
    std::os::unix::fs::symlink(path.join("crate"), path.join("alias")).unwrap();
    std::fs::create_dir_all(path.join("tracked2[1]")).unwrap();
    std::fs::write(path.join("tracked2[1]/CACHEDIR.TAG"), "Signature").unwrap();
    std::fs::write(path.join("tracked2[1]/kept"), "source").unwrap();
    sandbox.run(&path, &["add", "-f", "tracked2[[]1]/kept"]);
    std::fs::create_dir_all(path.join("crate/tracked3")).unwrap();
    std::fs::write(path.join("crate/tracked3/CACHEDIR.TAG"), "Signature").unwrap();
    std::fs::write(path.join("crate/tracked3/kept"), "source").unwrap();
    sandbox.run(&path, &["add", "-f", "crate/tracked3/kept"]);
    let listed = list(&["target", "src/target", "tracked", "linked", "missing"]);
    let git = &sandbox.git;
    let cleared = git.clear_build(REPO, TICKET, Some(&listed)).unwrap();
    let paths: Vec<(&str, bool)> = cleared
        .iter()
        .map(|c| (c.path.as_str(), c.skipped.is_none()))
        .collect();
    assert_eq!(
        paths,
        [
            ("target", true),
            ("src/target", false),
            ("tracked", false),
            ("linked", false)
        ]
    );
    assert!(!path.join("target").exists());
    let more = sandbox
        .git
        .clear_build(
            REPO,
            TICKET,
            Some(&list(&["alias/tracked3", "tracked2[1]"])),
        )
        .unwrap();
    assert!(more.iter().all(|c| c.skipped.is_some()), "{more:?}");
    assert!(path.join("crate/tracked3/kept").exists());
    assert!(path.join("tracked2[1]/kept").exists());
    assert!(path.join("crate/target/debug/out").exists());
    assert!(path.join("src/target/mod.rs").exists());
    assert!(path.join("tracked/debug/out").exists());
    assert!(outside.join("CACHEDIR.TAG").exists());
    assert!(path.join("README").exists());
}

/// No `park_clean`: every tagged `target` goes at any depth, as before
/// the key; an untagged one stays, and one holding a tracked file is skipped.
#[test]
fn clearing_the_build_with_no_paths_removes_every_tagged_target_directory() {
    let sandbox = Sandbox::new();
    let path = sandbox.git.worktree(REPO, TICKET).unwrap().path;
    for build in ["target", "crate/target", "app/deep/target"] {
        std::fs::create_dir_all(path.join(build)).unwrap();
        std::fs::write(path.join(build).join("CACHEDIR.TAG"), "Signature").unwrap();
    }
    std::fs::create_dir_all(path.join("src/target")).unwrap();
    std::fs::write(path.join("src/target/mod.rs"), "source").unwrap();
    std::fs::create_dir_all(path.join("kept/target")).unwrap();
    std::fs::write(path.join("kept/target/CACHEDIR.TAG"), "Signature").unwrap();
    sandbox.run(&path, &["add", "-f", "kept/target/CACHEDIR.TAG"]);
    let cleared = sandbox.git.clear_build(REPO, TICKET, None).unwrap();
    let skipped = cleared.iter().find(|c| c.skipped.is_some()).unwrap();
    assert_eq!(skipped.path, "kept/target");
    assert!(path.join("kept/target/CACHEDIR.TAG").exists());
    let mut named: Vec<_> = (cleared.iter().filter(|c| c.skipped.is_none()))
        .map(|c| c.path.as_str())
        .collect();
    named.sort_unstable();
    assert_eq!(named, ["app/deep/target", "crate/target", "target"]);
    let gone = |p: &str| !path.join(p).exists();
    assert!(gone("target") && gone("crate/target") && gone("app/deep/target"));
    assert!(path.join("crate").exists() && path.join("src/target/mod.rs").exists());
}

/// A path whose deletion fails does not cost the result of the path
/// deleted before it: both come back, the second skipped.
#[test]
fn a_failed_delete_keeps_the_result_of_the_path_deleted_before_it() {
    use std::os::unix::fs::PermissionsExt;
    let sandbox = Sandbox::new();
    let path = sandbox.git.worktree(REPO, TICKET).unwrap().path;
    for build in ["target", "ro/target"] {
        std::fs::create_dir_all(path.join(build)).unwrap();
        std::fs::write(path.join(build).join("CACHEDIR.TAG"), "Signature").unwrap();
    }
    let ro = path.join("ro");
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
    let listed = ["target".to_string(), "ro/target".to_string()];
    let git = &sandbox.git;
    let cleared = git.clear_build(REPO, TICKET, Some(&listed)).unwrap();
    std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(cleared.len(), 2, "{cleared:?}");
    assert!(cleared[0].skipped.is_none() && !path.join("target").exists());
    // A superuser can delete under a read-only parent.
    if path.join("ro/target").exists() {
        assert!(
            cleared[1]
                .skipped
                .as_deref()
                .unwrap()
                .starts_with("cannot clear")
        );
    }
}

#[test]
fn a_worktree_on_a_remote_branch_starts_from_it_pushes_to_it_and_deletes_it() {
    let sandbox = Sandbox::new();
    assert_eq!(
        sandbox.git.worktree_on(REPO, TICKET, "fix/thing").unwrap(),
        None
    );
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
    assert_eq!(worktree.branch, "yard/t-7");
    let path = &worktree.path;
    assert_eq!(
        sandbox.run(path, &["rev-parse", "HEAD"]),
        sandbox.remote_head("fix/thing")
    );
    assert!(path.join("old").exists());

    sandbox.write(path, "new", "more\n");
    let commit = sandbox.git.commit(&worktree, "t-7: more").unwrap();
    assert_eq!(sandbox.git.push(&worktree, None).unwrap(), commit);
    assert_eq!(sandbox.remote_head("fix/thing"), commit.0);
    assert!(
        !sandbox
            .git
            .exists(&sandbox.root.join("remote.git"), "yard/t-7")
            .unwrap()
    );
    assert!(
        sandbox
            .git
            .is_ancestor(&worktree, &commit, &commit)
            .unwrap()
    );
    // Asked again, the worktree is the same one.
    assert_eq!(
        sandbox.git.worktree_on(REPO, TICKET, "fix/thing").unwrap(),
        Some(worktree.clone())
    );

    assert_eq!(
        sandbox.git.delete_branch(REPO, TICKET, None).unwrap(),
        "fix/thing"
    );
    assert!(
        !sandbox
            .git
            .exists(&sandbox.root.join("remote.git"), "fix/thing")
            .unwrap()
    );
}
