//! Edit-job git on the credential-free runner. These calls are serialized
//! by job key, not by a synthetic ticket, and never write to a remote.

use super::*;
use crate::ports::git::Git;
use crate::ports::git::live::LiveGit;
use crate::worker::protocol::JobGitCall;

impl Runner {
    pub(super) fn check_edit_cwd(&self, cwd: &Path) -> Result<(), PortError> {
        let root = fs::canonicalize(&self.config.worktrees)
            .map_err(|error| failed(format!("edit worktree root: {error}")))?;
        let path =
            fs::canonicalize(cwd).map_err(|error| failed(format!("edit worktree cwd: {error}")))?;
        let relative = path
            .strip_prefix(&root)
            .map_err(|_| failed("edit job cwd is outside the runner's job-worktree root".into()))?;
        let parts: Vec<_> = relative.components().collect();
        if parts.len() != 3
            || !parts[2].as_os_str().to_str().is_some_and(|name| {
                name.strip_prefix("job-")
                    .and_then(|id| id.parse::<i64>().ok())
                    .is_some_and(|id| id > 0)
            })
        {
            return Err(failed(
                "edit job cwd is not a job worktree under the runner's root".into(),
            ));
        }
        Ok(())
    }

    pub(super) fn job_git(
        &self,
        peer: &Peer,
        job: i64,
        base_branch: &str,
        call: JobGitCall,
        token: Option<String>,
    ) -> Result<Answer, PortError> {
        if job <= 0 || self.config.review {
            return Err(failed(
                "edit git needs a positive job id on a lane runner".into(),
            ));
        }
        if token.is_some() {
            return Err(failed("edit jobs take no credential".into()));
        }
        let mut git = LiveGit::new(&self.config.clones, &self.config.worktrees);
        git.main = base_branch.into();
        git.credential_config = LiveGit::credential_config_from_env();
        let value = self.locked(&format!("job-{job}"), || {
            if !peer.open() {
                return Err(failed(format!(
                    "git for job {job}: the connection that sent it has dropped"
                )));
            }
            let value = match call {
                JobGitCall::Worktree { repo, base } => {
                    serde_json::to_value(git.job_worktree(&repo, job, &base)?)
                }
                JobGitCall::Path { repo } => {
                    serde_json::to_value(git.job_worktree_path(&repo, job)?)
                }
                JobGitCall::Push {
                    repo,
                    base,
                    message,
                } => serde_json::to_value(git.bundle_job(&repo, job, &base, &message)?),
                JobGitCall::Gate {
                    repo,
                    command,
                    timeout_secs,
                } => {
                    let relative = crate::ports::git::live::repo_path(&repo)?;
                    let dir = self
                        .config
                        .worktrees
                        .join(relative)
                        .join(format!("job-{job}"));
                    if dir.exists() {
                        self.check_edit_cwd(&dir)?;
                    }
                    serde_json::to_value(crate::activations::edit::run_gate(
                        &self.config.path,
                        &dir,
                        &command,
                        Duration::from_secs(timeout_secs),
                    ))
                }
                JobGitCall::Remove { repo } => {
                    serde_json::to_value(git.remove_job_worktree(&repo, job)?)
                }
            };
            value.map_err(|error| failed(format!("job git reply: {error}")))
        })??;
        Ok(Answer::Value(value))
    }
}
