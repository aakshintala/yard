//! Selects the object format of a worker-owned push repository, preserving
//! the old repository when a mismatched empty clone needs replacement.

use super::*;

impl LiveGit {
    /// The lane's commit is only a hint: verify it against the remote before
    /// moving anything. Never move a repository with refs or linked worktrees.
    pub(super) fn bare_repo_for_commit(
        &self,
        repo: &str,
        commit: &str,
    ) -> Result<PathBuf, PortError> {
        let bare = self.bare_repo(repo)?;
        let format = match (commit.len(), is_sha(commit)) {
            (40, true) => "sha1",
            (64, true) => "sha256",
            _ => return Err(failed(format!("{repo}: invalid commit object ID"))),
        };
        if fs::symlink_metadata(bare.join("HEAD")).is_ok_and(|m| m.is_file() && m.len() == 0) {
            let heads = format!("+refs/heads/*:refs/remotes/{REMOTE}/*");
            // The existing repair preserves the empty HEAD even if its retry
            // then reports an object mismatch.
            let _ = self.fetch_bare(&bare, &["fetch", "--quiet", "--prune", REMOTE, &heads]);
        }
        if self.git(&bare, &["rev-parse", "--show-object-format=storage"])? == format {
            return Ok(bare);
        }
        let refs = self.git(&bare, &["for-each-ref", "--format=%(refname)"])?;
        let worktrees = self.git(&bare, &["worktree", "list", "--porcelain"])?;
        if !refs.is_empty()
            || worktrees
                .lines()
                .filter(|line| line.starts_with("worktree "))
                .count()
                > 1
        {
            return Err(failed(format!(
                "{repo}: object format differs and the existing repository has refs or worktrees; it is left untouched"
            )));
        }
        let origin = self.git(&bare, &["remote", "get-url", REMOTE])?;
        let parent = bare.parent().unwrap_or(&self.clones);
        let root = parent.join(".yard-object-format-repair");
        fs::create_dir_all(&root).map_err(|e| failed(format!("{}: {e}", root.display())))?;
        static REPAIR: AtomicU32 = AtomicU32::new(0);
        let saved = repair_dir(&root, std::process::id(), &REPAIR)?;
        let replacement = saved.join("replacement");
        fs::create_dir(&replacement)
            .map_err(|e| failed(format!("{}: {e}", replacement.display())))?;
        self.git(
            &replacement,
            &[
                "init",
                "--quiet",
                "--bare",
                &format!("--object-format={format}"),
            ],
        )?;
        self.git(&replacement, &["remote", "add", REMOTE, &origin])?;
        let heads = format!("+refs/heads/*:refs/remotes/{REMOTE}/*");
        if let Err(error) = self.fetch_bare(
            &replacement,
            &["fetch", "--quiet", "--prune", REMOTE, &heads],
        ) {
            let _ = fs::remove_dir_all(&saved);
            return Err(error);
        }
        let previous = saved.join("previous");
        fs::rename(&bare, &previous).map_err(|e| failed(format!("{}: {e}", bare.display())))?;
        if let Err(error) = fs::rename(&replacement, &bare) {
            let restored = fs::rename(&previous, &bare);
            return Err(failed(format!(
                "{}: {error}; restore: {restored:?}",
                bare.display()
            )));
        }
        Ok(bare)
    }
}
