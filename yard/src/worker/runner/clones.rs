//! The runner's side of `clone_repo` and `remove_clone`: the clones under its
//! own `clones` root are the lane user's, so it makes and removes them.

use super::{Answer, Runner};
use crate::ports::PortError;
use crate::ports::git::live::clones::github_origin;
use crate::ports::job_runner::LaneToken;

impl Runner {
    /// Clone `repo` from GitHub. `github_token` reads it, for this one call:
    /// git gets it in its environment alone.
    pub(super) fn clone_repo(
        &self,
        repo: &str,
        github_token: Option<LaneToken>,
    ) -> Result<Answer, PortError> {
        let mut git = self.config.host_git(None);
        git.github_token = github_token.map(|token| token.0);
        git.make_clone(repo, &github_origin(repo))?;
        Ok(Answer::Value(serde_json::Value::Null))
    }

    pub(super) fn remove_clone(&self, repo: &str) -> Result<Answer, PortError> {
        self.config.host_git(None).remove_clone(repo)?;
        Ok(Answer::Value(serde_json::Value::Null))
    }
}
