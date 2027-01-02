//! The credential-holding half of edit-job pushes. Targets are derived
//! from the job key, never from a runner's reply or a ticket's branch.

use super::*;
use crate::ports::git::{JobPush, job_branch};

impl LiveGit {
    /// Ask for the runner's result under the bare repository lock. `source`
    /// checks connection liveness after that wait, just as `push_bundled`
    /// does. No job-controlled configuration runs with the worker token.
    pub(crate) fn push_bundled_job(
        &self,
        repo: &str,
        job: i64,
        source: impl FnOnce() -> Result<(JobPush, Option<String>), PortError>,
    ) -> Result<JobPush, PortError> {
        if job <= 0 {
            return Err(failed("an edit job needs a positive job id".into()));
        }
        let relative = repo_path(repo)?;
        let _bare = self.lock_clone(&relative)?;
        let (pushed, data) = source()?;
        let Some(head) = &pushed.head else {
            if pushed.branch.is_some() || data.is_some() {
                return Err(failed(
                    "an unchanged edit job supplied a branch or bundle".into(),
                ));
            }
            return Ok(pushed);
        };
        let branch = job_branch(job);
        if pushed.branch.as_deref() != Some(&branch) || !is_sha(&head.0) {
            return Err(failed(format!(
                "edit job {job} must push only {branch} at a commit"
            )));
        }
        let bare = self.bare_repo_for_commit(repo, &head.0)?;
        let reference = format!("refs/heads/{branch}");
        let heads = format!("+refs/heads/*:refs/remotes/{REMOTE}/*");
        self.fetch_bare(&bare, &["fetch", "--quiet", "--prune", REMOTE, &heads])?;
        if self.exists(&bare, &format!("refs/remotes/{REMOTE}/{branch}"))? {
            return Err(failed(format!(
                "{repo} already has a branch `{branch}` on its remote: a job's branch is never reused"
            )));
        }
        let data = data.ok_or_else(|| failed(format!("edit job {job} supplied no bundle")))?;
        let incoming = format!("refs/yard/incoming/job-{job}");
        self.fetch_named_bundle(
            &bare,
            &format!("job-{job}"),
            &reference,
            &incoming,
            &head.0,
            (&data, true),
        )?;
        // An empty lease is a create-only assertion, not permission to
        // rewrite anything. It also refuses a branch created after fetch,
        // even if it already points at this commit or one of its ancestors.
        let lease = format!("--force-with-lease={reference}:");
        let refspec = format!("{}:{reference}", head.0);
        let written = self.git(&bare, &["push", "--quiet", &lease, REMOTE, &refspec]);
        let _ = self.git(&bare, &["update-ref", "-d", &incoming]);
        written?;
        Ok(pushed)
    }
}
