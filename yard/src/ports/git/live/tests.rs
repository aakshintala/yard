use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::diff::header_path;
use super::port::numstat_lines;
use super::{GLOBAL_CONFIG, LiveGit, NOTHING_TO_COMMIT};
use crate::ports::PortError;
use crate::ports::git::{
    EmptyPush, FileLines, Git, Located, MergeMain, Migrations, OnMain, RENUMBER_MESSAGE, Remerged,
    Renumber, Resolution, Start, Undone, VersionFormat, Worktree,
};
use crate::types::{CommitSha, TicketId};

const REPO: &str = "example/widgets";
const TICKET: TicketId = TicketId(7);

/// A bare remote with one commit on `main`, a clone of it, and an adapter
/// over both, all in a fresh temporary directory removed on drop.
struct Sandbox {
    root: PathBuf,
    git: LiveGit,
}

impl Sandbox {
    /// A fresh sandbox: a copy of this process's [`Sandbox::template`],
    /// with the clone's remote pointed at the copy's own.
    fn new() -> Sandbox {
        let root = crate::testing::temp_path("live-git");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let template = Sandbox::template();
        copy_trees(["remote.git", "clones"].map(|dir| (template.join(dir), root.join(dir))));
        let sandbox = Sandbox {
            git: LiveGit::new(root.join("clones"), root.join("worktrees")),
            root,
        };
        let config = sandbox.git.clones.join(REPO).join(".git/config");
        let text = fs::read_to_string(&config).unwrap();
        let (from, to) = (template.join("remote.git"), sandbox.root.join("remote.git"));
        let text = text.replace(&*from.to_string_lossy(), &to.to_string_lossy());
        fs::write(&config, text).unwrap();
        sandbox
    }

    /// The sandbox every [`Sandbox::new`] of this process copies, built once
    /// with git: a bare remote with one commit on `main` and the adapter's
    /// clone of it. Copying it saves each test the dozen git processes.
    fn template() -> &'static Path {
        static TEMPLATE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        TEMPLATE.get_or_init(|| {
            let root = crate::testing::temp_path("live-git-template");
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            let sandbox = Sandbox {
                git: LiveGit::new(root.join("clones"), root.join("worktrees")),
                root,
            };
            sandbox.run(
                &sandbox.root,
                &["init", "--quiet", "--bare", "-b", "main", "remote.git"],
            );
            let seed = sandbox.checkout("seed");
            sandbox.write(&seed, "README", "widgets\n");
            sandbox.run(&seed, &["add", "README"]);
            sandbox.run(&seed, &["commit", "--quiet", "-m", "first"]);
            sandbox.run(&seed, &["push", "--quiet", "origin", "main"]);
            let clone = sandbox.git.clones.join(REPO);
            fs::create_dir_all(clone.parent().unwrap()).unwrap();
            sandbox.clone_to(&clone);
            // Kept for the whole process: it is removed with the temp root.
            let root = sandbox.root.clone();
            std::mem::forget(sandbox);
            root
        })
    }

    fn run(&self, dir: &Path, args: &[&str]) -> String {
        self.git.git(dir, args).unwrap()
    }

    fn clone_to(&self, dir: &Path) {
        let remote = self.root.join("remote.git");
        let args = [
            "clone".as_ref(),
            "--quiet".as_ref(),
            remote.as_os_str(),
            dir.as_os_str(),
        ];
        self.git.git(&self.root, &args).unwrap();
        // Identity and signing are set in the clone so no user config matters.
        // Writing the same local config directly avoids three git processes
        // for each stand-in checkout.
        let config = dir.join(".git/config");
        let mut text = fs::read_to_string(&config).unwrap();
        text.push_str("\n[user]\n\tname = yard test\n\temail = yard-test@example.invalid\n[commit]\n\tgpgsign = false\n");
        fs::write(config, text).unwrap();
    }

    /// A second clone, standing in for someone else pushing to the remote.
    fn checkout(&self, name: &str) -> PathBuf {
        let dir = self.root.join(name);
        self.clone_to(&dir);
        dir
    }

    fn write(&self, dir: &Path, file: &str, text: &str) {
        let path = dir.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// Commit `file` with `text` on `main` in a fresh clone and push it.
    fn push_to_main(&self, name: &str, file: &str, text: &str) {
        let other = self.checkout(name);
        self.write(&other, file, text);
        self.run(&other, &["add", file]);
        self.run(&other, &["commit", "--quiet", "-m", "main moves"]);
        self.run(&other, &["push", "--quiet", "origin", "main"]);
    }

    /// Main moves to the branch's pushed head, as a fast-forward merge does.
    fn fast_forward_main_to_branch(&self, branch: &str) {
        let remote = self.root.join("remote.git");
        let head = self.run(&remote, &["rev-parse", branch]);
        self.run(&remote, &["update-ref", "refs/heads/main", head.as_str()]);
    }

    fn remote_head(&self, branch: &str) -> String {
        self.run(&self.root.join("remote.git"), &["rev-parse", branch])
    }
}

/// Copy each tree `from` to its `to`, as git laid them out: each file's
/// modified time is kept, and files hard linked to each other across the
/// trees, as a local clone links its objects to its remote's, are linked to
/// each other in the copies, but never to the originals.
fn copy_trees<const N: usize>(trees: [(PathBuf, PathBuf); N]) {
    use std::os::unix::fs::MetadataExt;
    let mut linked: HashMap<(u64, u64), PathBuf> = HashMap::new();
    let mut stack = trees.to_vec();
    while let Some((from, to)) = stack.pop() {
        fs::create_dir_all(&to).unwrap();
        for entry in fs::read_dir(&from).unwrap() {
            let entry = entry.unwrap();
            let (source, target) = (entry.path(), to.join(entry.file_name()));
            let meta = fs::symlink_metadata(&source).unwrap();
            if meta.is_dir() {
                stack.push((source, target));
            } else if meta.file_type().is_symlink() {
                std::os::unix::fs::symlink(fs::read_link(&source).unwrap(), &target).unwrap();
            } else if let Some(first) = linked.get(&(meta.dev(), meta.ino())) {
                fs::hard_link(first, &target).unwrap();
            } else {
                fs::copy(&source, &target).unwrap();
                let file = fs::File::options().write(true).open(&target);
                let file = file.or_else(|_| {
                    // A read-only file, as git's objects are: opened for
                    // its times with write allowed for a moment.
                    let mut open = meta.permissions();
                    open.set_mode(open.mode() | 0o200);
                    fs::set_permissions(&target, open)?;
                    fs::File::options().write(true).open(&target)
                });
                file.unwrap()
                    .set_modified(meta.modified().unwrap())
                    .unwrap();
                fs::set_permissions(&target, meta.permissions()).unwrap();
                if meta.nlink() > 1 {
                    linked.insert((meta.dev(), meta.ino()), target);
                }
            }
        }
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn message(error: PortError) -> String {
    error.to_string()
}

/// A worktree with one commit, an untracked file, a staged change, an
/// unstaged one and an ignored file.
fn dirty(sandbox: &Sandbox) -> (Worktree, CommitSha) {
    let worktree = sandbox.git.worktree(REPO, TICKET).unwrap();
    sandbox.write(&worktree.path, ".gitignore", "target/\n");
    sandbox.write(&worktree.path, "committed", "one\n");
    let commit = sandbox.git.commit(&worktree, "t-7: work").unwrap();
    sandbox.write(&worktree.path, "untracked", "two\n");
    sandbox.write(&worktree.path, "README", "changed\n");
    sandbox.write(&worktree.path, "staged", "three\n");
    sandbox.run(&worktree.path, &["add", "staged"]);
    sandbox.write(&worktree.path, "target/build", "ignored\n");
    (worktree, commit)
}

/// A git call learns at once that its child ended, with its status; a child
/// still running at the limit is left unreaped, so killing it reaches it and
/// no process that took its pid over.
#[test]
fn a_git_call_waits_for_its_child_and_leaves_a_late_one_to_kill() {
    use std::os::unix::process::ExitStatusExt;
    let mut quick = crate::testing::command("sh")
        .args(["-c", "exit 3"])
        .spawn()
        .unwrap();
    let status = super::plumbing::wait_within(&mut quick, Duration::from_secs(60));
    assert_eq!(status.unwrap().and_then(|status| status.code()), Some(3));

    let mut slow = crate::testing::command("sleep").arg("60").spawn().unwrap();
    let status = super::plumbing::wait_within(&mut slow, Duration::from_millis(100));
    assert!(status.unwrap().is_none());
    slow.kill().unwrap();
    assert_eq!(slow.wait().unwrap().signal(), Some(9));
}

mod branch_lines;
mod branches;
mod build_history;
mod clones;
mod credentials;
mod deploy;
mod files;
mod follow_up;
mod jobs;
mod kept;
mod merge;
mod merge_saves;
mod patch;
mod renumber;
mod reset_keep;
mod saved_named;
mod saves;
mod scratch;
mod start;
mod worktree;
