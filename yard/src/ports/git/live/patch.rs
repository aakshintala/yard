//! Committing one patch by itself ([`Git::commit_patch`]).
//!
//! [`Git::commit_patch`]: super::super::Git::commit_patch

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use super::super::{PatchCommit, Worktree};
use super::{LiveGit, REMOTE};
use crate::ports::PortError;
use crate::types::CommitSha;

impl LiveGit {
    pub(super) fn apply_commit(
        &self,
        worktree: &Worktree,
        patch: &str,
        message: &str,
    ) -> Result<PatchCommit, PortError> {
        let path = &worktree.path;
        let git_dir = PathBuf::from(self.git(path, &["rev-parse", "--absolute-git-dir"])?);
        let file = git_dir.join("yard-commit.patch");
        let index = git_dir.join("yard-commit-index");
        fs::write(&file, patch)
            .map_err(|error| super::failed(format!("{}: {error}", file.display())))?;
        let made = self.apply_from(worktree, &file, &index, message);
        let _ = fs::remove_file(&file);
        let _ = fs::remove_file(&index);
        made
    }

    /// [`LiveGit::apply_commit`] of the patch in `file`, building trees in
    /// the temporary `index`.
    fn apply_from(
        &self,
        worktree: &Worktree,
        file: &Path,
        index: &Path,
        message: &str,
    ) -> Result<PatchCommit, PortError> {
        let path = &worktree.path;
        let env = [("GIT_INDEX_FILE", index.as_os_str())];
        let apply = [OsStr::new("apply"), OsStr::new("--whitespace=nowarn")];
        // `git apply` with `more` before the patch file, on the temporary
        // index holding `tree`'s files.
        let on_tree = |tree: &str, more: &[&str]| {
            self.git_env(path, &["read-tree", tree], &env)?;
            let mut args = apply.to_vec();
            args.push(OsStr::new("--cached"));
            args.extend(more.iter().map(OsStr::new));
            args.push(file.as_os_str());
            self.run_env(path, &args, &env)
        };
        let head = self.head(path)?;
        // A commit of this patch alone, with its test edited since or not.
        let past_main = format!("refs/remotes/{REMOTE}/{}..HEAD", self.main);
        let grep = format!("--grep={message}");
        let args = [
            "rev-list",
            "--no-merges",
            "--fixed-strings",
            &grep,
            &past_main,
        ];
        for commit in self.git(path, &args)?.lines() {
            if on_tree(&format!("{commit}^"), &[])?.success
                && self.git_env(path, &["write-tree"], &env)?
                    == self.git(path, &["rev-parse", &format!("{commit}^{{tree}}")])?
            {
                // A run that died between moving the branch and the index
                // left the index without the patch: finish it.
                if commit == head.0 {
                    self.index_commit(path, &head)?;
                }
                return Ok(PatchCommit::AlreadyIn);
            }
        }
        if on_tree("HEAD", &["--reverse", "--check"])?.success {
            return Ok(PatchCommit::AlreadyIn);
        }
        let applied = on_tree("HEAD", &[])?;
        if !applied.success {
            return Ok(PatchCommit::DoesNotApply(applied.stderr.trim().to_string()));
        }
        let tree = self.git_env(path, &["write-tree"], &env)?;
        let commit = self.git(path, &["commit-tree", &tree, "-p", &head.0, "-m", message])?;
        // The files hold the patch already where the diagnosis ran; on
        // another host they are written here.
        let worktree_apply = |more: &[&str]| {
            let mut args = apply.to_vec();
            args.extend(more.iter().map(OsStr::new));
            args.push(file.as_os_str());
            self.run(path, &args)
        };
        if !worktree_apply(&["--reverse", "--check"])?.success {
            let written = worktree_apply(&[])?;
            if !written.success {
                return Ok(PatchCommit::DoesNotApply(written.stderr.trim().to_string()));
            }
        }
        let commit = CommitSha(commit);
        self.update_branch(worktree, &head, &commit)?;
        self.index_commit(path, &commit)?;
        Ok(PatchCommit::Committed(commit))
    }

    /// Make the worktree's index hold what `commit`, its head, changed. No
    /// other entry and no file moves, so it may run again.
    fn index_commit(&self, path: &Path, commit: &CommitSha) -> Result<(), PortError> {
        let parent = format!("{}^", commit.0);
        let args = [
            "diff-tree",
            "-r",
            "--name-only",
            "--no-renames",
            "-z",
            &parent,
            &commit.0,
        ];
        let changed = self.run(path, &args)?;
        if !changed.success {
            return Err(changed.failure(&args));
        }
        let mut reset = vec!["reset", "--quiet", &commit.0, "--"];
        reset.extend(changed.stdout.split('\0').filter(|name| !name.is_empty()));
        self.git(path, &reset)?;
        Ok(())
    }
}
