//! `build.rs`'s `YARD_VERSION`: the version `yardd` and a worker compare
//! (D24). The script's own code is included here so that a test runs it.

// `build.rs` and `hermetic.rs` both include `build_env_allow.rs`.
#[allow(dead_code, clippy::duplicate_mod)]
#[path = "../build.rs"]
mod build_script;

use std::path::{Path, PathBuf};

use crate::hermetic;

use build_script::Version;

/// A directory under the temp dir, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let root = hermetic::temp_path(&format!("version-{name}"));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        Dir(root)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn git(dir: &Path, args: &[&str]) {
    let out = hermetic::command("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

fn suffix(text: &str) -> &str {
    text.strip_prefix(concat!(env!("CARGO_PKG_VERSION"), "+"))
        .unwrap_or_else(|| panic!("{text} names no build"))
}

/// A branch whose ref `git gc` packed has no file of its own. Advancing it
/// makes one; a watched path must change when that commit advances.
#[test]
fn a_packed_branch_that_advances_is_seen_by_what_the_script_watches() {
    let repo = Dir::new("packed");
    let dir = &repo.0;
    git(dir, &["init", "-q", "-b", "work/one"]);
    git(dir, &["commit", "-q", "--allow-empty", "-m", "first"]);
    git(dir, &["pack-refs", "--all"]);
    let loose = dir.join(".git/refs/heads/work/one");
    assert!(!loose.exists(), "the ref should be packed");

    let before = Version::of(dir);
    assert!(
        before.watch.iter().all(|path| path.exists()),
        "{:?}: a path that does not exist reruns the script on every build",
        before.watch
    );

    let watched_before: Vec<_> = before
        .watch
        .iter()
        .map(|path| {
            if path.is_file() {
                Some(std::fs::read(path).unwrap())
            } else {
                None
            }
        })
        .collect();
    git(dir, &["commit", "-q", "--allow-empty", "-m", "second"]);
    assert!(loose.exists(), "advancing the branch makes its ref file");
    assert!(
        before.watch.iter().zip(&watched_before).any(|(path, old)| {
            old.as_ref()
                .is_some_and(|old| std::fs::read(path).ok().as_ref() != Some(old))
        }),
        "no watched file changed: {:?}",
        before.watch
    );
    assert_ne!(before.text, Version::of(dir).text);
}

/// With no git history to name, the version still differs between sources.
#[test]
fn a_build_with_no_git_names_its_sources() {
    let tree = Dir::new("archive");
    let src = tree.0.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("lib.rs"), "fn one() {}").unwrap();
    let one = Version::of(&tree.0);
    let hex = suffix(&one.text);
    assert_eq!(hex.len(), 12, "{}", one.text);
    assert!(hex.bytes().all(|b| b.is_ascii_hexdigit()), "{}", one.text);
    assert_eq!(one.text, Version::of(&tree.0).text);

    std::fs::write(src.join("lib.rs"), "fn two() {}").unwrap();
    assert_ne!(one.text, Version::of(&tree.0).text);
    assert!(Version::of(&tree.0).watch.contains(&src));
}

/// Path dependencies are part of yardd and the worker: a change confined
/// to either crate still changes the archive version and is watched.
#[test]
fn a_build_with_no_git_names_a_change_to_each_path_dependency() {
    for dependency in ["harness", "values"] {
        let tree = Dir::new(&format!("archive-{dependency}"));
        let src = tree.0.join("src");
        let dependency_src = tree.0.join(dependency).join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&dependency_src).unwrap();
        std::fs::write(src.join("lib.rs"), "fn one() {}").unwrap();
        std::fs::write(dependency_src.join("lib.rs"), "fn one() {}").unwrap();
        let one = Version::of(&tree.0);
        std::fs::write(dependency_src.join("lib.rs"), "fn two() {}").unwrap();
        let two = Version::of(&tree.0);
        assert_ne!(one.text, two.text, "{dependency}");
        assert!(two.watch.contains(&tree.0.join(dependency)), "{dependency}");
    }
}

/// A build run from a git hook has `GIT_DIR` set to the repository being
/// committed to, which `git -C` does not override. The two tests above run
/// again in a child with it set to another repository: each must still see
/// its own.
#[test]
fn a_build_with_git_dir_set_to_another_repository_names_its_own_sources() {
    let other = Dir::new("selected");
    git(&other.0, &["init", "-q", "-b", "other"]);
    git(&other.0, &["commit", "-q", "--allow-empty", "-m", "other"]);
    let (_, module) = module_path!().split_once("::").unwrap();
    for name in [
        "a_packed_branch_that_advances_is_seen_by_what_the_script_watches",
        "a_build_with_no_git_names_its_sources",
    ] {
        let out = hermetic::command(std::env::current_exe().unwrap())
            .args(["--exact", &format!("{module}::{name}"), "--test-threads=1"])
            .env("GIT_DIR", other.0.join(".git"))
            .env("GIT_WORK_TREE", &other.0)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{name} with GIT_DIR set: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
