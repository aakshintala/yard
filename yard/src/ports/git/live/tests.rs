use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::diff::header_path;
use super::{GLOBAL_CONFIG, LiveGit, NOTHING_TO_COMMIT};
use crate::ports::PortError;
use crate::ports::git::{
    Git, Located, MergeMain, Migrations, RENUMBER_MESSAGE, Remerged, Renumber, Resolution, Start,
    Undone, VersionFormat, Worktree,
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
    fn new() -> Sandbox {
        let root = crate::testing::temp_path("live-git");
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
        sandbox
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
        self.run(dir, &["config", "user.name", "yard test"]);
        self.run(dir, &["config", "user.email", "yard-test@example.invalid"]);
        self.run(dir, &["config", "commit.gpgsign", "false"]);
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

    fn remote_head(&self, branch: &str) -> String {
        self.run(&self.root.join("remote.git"), &["rev-parse", branch])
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

mod branches;
mod credentials;
mod deploy;
mod files;
mod follow_up;
mod merge;
mod renumber;
mod saves;
mod start;
mod worktree;
