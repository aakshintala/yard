//! [`LiveGit`]'s edit jobs (harness.md, Edit mode; t-1211): the worktree a
//! `yard job run --edit` job edits in, the push of its branch `job/<id>`,
//! and the worktree's removal. [`Git`]'s `job_worktree`, `push_job` and
//! `remove_job_worktree` call these.
//!
//! Edit it for: where an edit job's worktree is made, or how its branch is
//! pushed. A ticket's worktree is `plumbing.rs`'s.

use super::*;
use crate::ports::git::{JobPush, job_branch};

impl LiveGit {
    /// Edit job `job`'s worktree in the repo at `relative`:
    /// `<worktrees>/owner/name/job-<id>` on branch `job/<id>`. A ticket's
    /// is `t-<n>`, so the two never meet.
    fn job_located(&self, relative: &Path, job: i64) -> Worktree {
        Worktree {
            path: self.worktrees.join(relative).join(format!("job-{job}")),
            branch: job_branch(job),
        }
    }

    pub(super) fn make_job_worktree(
        &self,
        repo: &str,
        job: i64,
        base: &str,
    ) -> Result<Worktree, PortError> {
        let relative = repo_path(repo)?;
        let clone = self.clones.join(&relative);
        let worktree = self.job_located(&relative, job);
        if worktree.path.exists() {
            return Err(failed(format!(
                "edit job {job}'s worktree {} is already there",
                worktree.path.display()
            )));
        }
        let _clone = self.lock_clone(&relative)?;
        self.git(&clone, &["worktree", "prune"])?;
        self.git(&clone, &["fetch", "--quiet", "--prune", REMOTE])?;
        let start = self.resolve_base(&clone, base)?.ok_or_else(|| {
            failed(format!(
                "{repo} has no branch, tag or commit `{base}` on its remote"
            ))
        })?;
        let pushed = format!("refs/remotes/{REMOTE}/{}", worktree.branch);
        if self.exists(&clone, &pushed)? {
            return Err(failed(format!(
                "{repo} already has a branch `{}` on its remote: a job's branch is never reused",
                worktree.branch
            )));
        }
        // A local branch of that name was left by a job cut short before it
        // pushed: nothing on the remote holds it, so it starts again.
        let local = format!("refs/heads/{}", worktree.branch);
        if self.exists(&clone, &local)? {
            self.git(&clone, &["branch", "--quiet", "-D", &worktree.branch])?;
        }
        let add = [
            "worktree".as_ref(),
            "add".as_ref(),
            "--quiet".as_ref(),
            "--no-track".as_ref(),
            "-b".as_ref(),
            worktree.branch.as_ref(),
            worktree.path.as_os_str(),
            start.as_ref(),
        ];
        self.git(&clone, &add)?;
        // The commit the job started from: its diff and its ahead count are
        // taken against it, whatever the base ref does after.
        self.git(
            &clone,
            &[
                "config",
                &format!("branch.{}.yardbase", worktree.branch),
                &start,
            ],
        )?;
        // No credential helper is set in the worktree, as a lane's is: the
        // job never pushes, yardd does from the clone (`push_job_branch`).
        Ok(worktree)
    }

    pub(super) fn push_job_branch(
        &self,
        repo: &str,
        job: i64,
        base: &str,
        message: &str,
    ) -> Result<JobPush, PortError> {
        let relative = repo_path(repo)?;
        let clone = self.clones.join(&relative);
        let worktree = self.job_located(&relative, job);
        let path = &worktree.path;
        if !path.exists() {
            return Err(failed(format!(
                "edit job {job}'s worktree {} is gone",
                path.display()
            )));
        }
        self.git(path, &["add", "--all"])?;
        let staged = self.run(path, &["diff", "--cached", "--quiet", "--exit-code"])?;
        if !staged.success {
            self.git(path, &["commit", "--quiet", "--no-verify", "-m", message])?;
        }
        let started = self.run(
            &clone,
            &[
                "config",
                "--get",
                &format!("branch.{}.yardbase", worktree.branch),
            ],
        )?;
        let base = match started.success && !started.stdout.trim().is_empty() {
            true => started.stdout.trim().to_string(),
            false => self
                .resolve_base(&clone, base)?
                .ok_or_else(|| failed(format!("edit job {job}'s base `{base}` is gone")))?,
        };
        let range = format!("{base}...HEAD");
        let stat = self.git(path, &["diff", "--shortstat", &range])?;
        let ahead = self.git(path, &["rev-list", "--count", &format!("{base}..HEAD")])?;
        if ahead == "0" {
            return Ok(JobPush {
                branch: None,
                head: None,
                diff_stat: "no change".to_string(),
            });
        }
        let head = self.head(path)?;
        let _clone = self.lock_clone(&relative)?;
        // A push of a new branch from the clone, which shares the
        // worktree's objects and holds yardd's credentials. Never forced:
        // the empty lease value says the branch must not exist on the
        // remote now, so a branch of that name created since the fetch
        // refuses the push even when it is an ancestor of the head.
        let refspec = format!("{}:refs/heads/{}", head.0, worktree.branch);
        let lease = format!("--force-with-lease=refs/heads/{}:", worktree.branch);
        // The remote already holds this very commit on the branch: an
        // earlier finish pushed it and yardd stopped before recording that.
        // Only a branch at another commit is refused, by the lease.
        let there = self.git(
            &clone,
            &[
                "ls-remote",
                REMOTE,
                &format!("refs/heads/{}", worktree.branch),
            ],
        )?;
        if there.split_whitespace().next() != Some(head.0.as_str()) {
            self.git(&clone, &["push", "--quiet", &lease, REMOTE, &refspec])?;
        }
        Ok(JobPush {
            branch: Some(worktree.branch.clone()),
            head: Some(head),
            diff_stat: match stat.is_empty() {
                true => "no change".to_string(),
                false => stat,
            },
        })
    }

    /// The commit `base` names in the clone, after a fetch: a remote branch
    /// (`main`, or `refs/heads/main`), a tag, a full ref, or a commit id.
    /// A name the clone does not hold is asked of the remote once.
    fn resolve_base(&self, clone: &Path, base: &str) -> Result<Option<String>, PortError> {
        if base.starts_with('-') || base.trim().is_empty() {
            return Ok(None);
        }
        let branch = base.strip_prefix("refs/heads/").unwrap_or(base);
        let candidates = [
            format!("refs/remotes/{REMOTE}/{branch}"),
            format!("refs/tags/{base}"),
            base.to_string(),
        ];
        let find = |name: &str| -> Result<Option<String>, PortError> {
            let commit = format!("{name}^{{commit}}");
            let found = self.run(clone, &["rev-parse", "--verify", "--quiet", &commit])?;
            Ok((found.success && !found.stdout.trim().is_empty())
                .then(|| found.stdout.trim().to_string()))
        };
        for name in &candidates {
            if let Some(sha) = find(name)? {
                return Ok(Some(sha));
            }
        }
        // A commit or ref the fetch did not bring: ask for it by name.
        let asked = self.run(clone, &["fetch", "--quiet", REMOTE, base])?;
        match asked.success {
            true => find("FETCH_HEAD"),
            false => Ok(None),
        }
    }

    pub(super) fn drop_job_worktree(&self, repo: &str, job: i64) -> Result<(), PortError> {
        let relative = repo_path(repo)?;
        let clone = self.clones.join(&relative);
        let worktree = self.job_located(&relative, job);
        let path = &worktree.path;
        let _clone = self.lock_clone(&relative)?;
        if path.exists() {
            let args = [
                "worktree".as_ref(),
                "remove".as_ref(),
                "--force".as_ref(),
                "--force".as_ref(),
                path.as_os_str(),
            ];
            let removed = self.run(&clone, &args)?;
            if !removed.success && path.exists() {
                if self.registered(&clone, path)? || !self.inside_root(path)? {
                    return Err(removed.failure(&args));
                }
                fs::remove_dir_all(path).map_err(|error| {
                    failed(format!("cannot remove {}: {error}", path.display()))
                })?;
            }
        }
        self.git(&clone, &["worktree", "prune"])?;
        Ok(())
    }
}
