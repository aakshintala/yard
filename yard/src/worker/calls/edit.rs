//! Job-keyed edit calls: forward credential-free disk operations, and
//! transfer bundles to the worker's protected bare repository for pushes.

use super::*;
use crate::ports::git::JobPush;
use crate::worker::protocol::JobGitCall;

impl Worker {
    pub(super) fn edit_git(
        &self,
        link: &Link,
        job: i64,
        base_branch: &str,
        call: JobGitCall,
        token: Option<String>,
    ) -> Result<serde_json::Value, PortError> {
        if job <= 0 || self.config.review || token.is_some() {
            return Err(failed(
                "edit git needs a positive job id, a lane worker and no credential".into(),
            ));
        }
        let request = Message::JobGit {
            id: 0,
            job,
            base_branch: base_branch.into(),
            call: call.clone(),
            token: None,
        };
        let runner = |link: &Link| match link.call(request.clone())? {
            Message::Reply { ok, .. } => Ok(ok),
            Message::Error { error, .. } => Err(error.into_port("git")),
            other => Err(failed(format!("unexpected job git reply: {other:?}"))),
        };
        let JobGitCall::Push { repo, .. } = call else {
            return runner(link);
        };
        let push = |link: &Link, worker_token: &str| {
            let mut bare = LiveGit::new(self.config.bare(), self.config.bare());
            bare.main = base_branch.into();
            bare.credential_config = LiveGit::credential_config_from_env();
            bare.yard = Some(self.config.yard.clone());
            bare.url = self.config.url.clone();
            bare.token = Some(worker_token.into());
            let result = bare.push_bundled_job(&repo, job, || {
                if !link.is_alive() {
                    return Err(failed(format!(
                        "git for job {job}: the connection that sent it has dropped"
                    )));
                }
                let bundled: (JobPush, Option<String>) = serde_json::from_value(runner(link)?)
                    .map_err(|error| failed(format!("the runner's job bundle: {error}")))?;
                Ok(bundled)
            })?;
            serde_json::to_value(result).map_err(|error| failed(error.to_string()))
        };
        let first = {
            let _holding = self.gate.hold();
            let held = self.token();
            let rebound = self.rebound(link);
            (push(rebound.as_deref().unwrap_or(link), &held), held)
        };
        match first {
            (Err(_), used) if used != self.token() => {
                let _holding = self.gate.hold();
                let rebound = self.rebound(link);
                push(rebound.as_deref().unwrap_or(link), &self.token())
            }
            (written, _) => written,
        }
    }
}
