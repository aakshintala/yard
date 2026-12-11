//! `build.rs`'s `YARD_VERSION`: the version `yardd` and a worker compare
//! (D24). The script's own code is included here so that a test runs it.

// `build.rs` and `hermetic.rs` both include `build_env_allow.rs`.
#[allow(dead_code, clippy::duplicate_mod)]
#[path = "../build.rs"]
mod build_script;

use std::path::{Path, PathBuf};

#[allow(clippy::duplicate_mod)]
#[path = "../src/testing/hermetic.rs"]
mod hermetic;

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
/// makes one, which changes neither `HEAD` nor `packed-refs`, so what the
/// script watches must contain the place the file appears.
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

    git(dir, &["commit", "-q", "--allow-empty", "-m", "second"]);
    assert!(loose.exists(), "advancing the branch makes its ref file");
    assert!(
        before.watch.iter().any(|path| loose.starts_with(path)),
        "{loose:?} is under none of {:?}",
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
