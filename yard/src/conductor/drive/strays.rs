//! After a review or verify job, the worktree put back at the head it judged
//! (`docs/design/pipeline.md`, the review and verify nodes; D-640-1). A
//! reviewer produces findings, not work: a file it changed or wrote would
//! make the next step refuse a dirty worktree, and saved as a wip commit it
//! would be carried into the build that resumes from it. So nothing is saved;
//! the stray paths are discarded and named in `worktree.reset`.

use serde_json::{Value, json};

use super::{Conductor, ConductorError};
use crate::conductor::position::Facts;
use crate::types::{CommitSha, JobId, TicketId};

/// The event a review or verify job that left the worktree dirty records.
pub const WORKTREE_RESET: &str = "worktree.reset";

/// The most stray paths `worktree.reset` names; `count` gives them all.
pub const PATHS_SHOWN: usize = 50;

impl Conductor<'_> {
    /// Discard what review or verify job `job` left in the ticket's worktree,
    /// putting it at `on`, the head the job judged (the worktree's own head
    /// when it was given none), and record `worktree.reset` with the job's
    /// end when there was any. Called after every such job, whatever its
    /// outcome. A discard that fails fails no job: the worktree stays as the
    /// job left it, and the next step parks on it as before.
    pub(super) fn reset_strays(
        &self,
        ticket: TicketId,
        job: JobId,
        on: Option<&CommitSha>,
    ) -> Result<(), ConductorError> {
        let Some(worktree) = Facts::fold(&self.events(ticket)?).worktree else {
            return Ok(());
        };
        let head = match on {
            Some(head) => Ok(head.clone()),
            None => self.git.current_head(&worktree),
        };
        let discarded = head.and_then(|head| {
            let paths = self.git.discard_strays(&worktree, &head)?;
            Ok((head, paths))
        });
        match discarded {
            Ok((_, paths)) if paths.is_empty() => {}
            Ok((head, paths)) => {
                let payload = reset_payload(job, &head, &paths);
                // Written at once, not held for the job's end: a pass that
                // stops here (a refused renewal) drops what it holds, and
                // the paths cannot be found again once discarded.
                self.store
                    .append_held(self.held(ticket), WORKTREE_RESET, &payload)?;
            }
            Err(error) => eprintln!(
                "yardd: {ticket}: putting the worktree back after job {}: {error}",
                job.0
            ),
        }
        Ok(())
    }
}

/// `worktree.reset`'s payload: the job, the head the worktree was put at,
/// the first [`PATHS_SHOWN`] stray paths and how many there were.
fn reset_payload(job: JobId, head: &CommitSha, paths: &[String]) -> Value {
    let shown = &paths[..paths.len().min(PATHS_SHOWN)];
    json!({"job": job.0, "head": head.0, "paths": shown, "count": paths.len()})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_payload_names_at_most_fifty_paths_and_counts_them_all() {
        let paths: Vec<String> = (0..60).map(|n| format!("stray-{n}")).collect();

        let payload = reset_payload(JobId(4), &CommitSha("abc".into()), &paths);

        assert_eq!(payload["job"], 4);
        assert_eq!(payload["head"], "abc");
        assert_eq!(payload["count"], 60);
        let shown = payload["paths"].as_array().unwrap();
        assert_eq!(shown.len(), PATHS_SHOWN);
        assert_eq!(shown[0], "stray-0");
        assert_eq!(shown[49], "stray-49");
    }
}
