//! After a review or verify job, the worktree put back at the head it judged
//! (`docs/design/pipeline.md`, the review and verify nodes; D-640-1). A
//! reviewer produces findings, not work: a file it changed or wrote would
//! make the next step refuse a dirty worktree, and saved as a wip commit it
//! would be carried into the build that resumes from it. So nothing is saved;
//! the stray paths are discarded and named in `worktree.reset`.
//!
//! The reviews of a `group` node share the worktree while they run: the
//! discard waits for the last of them, whose reset names what all of them
//! left.

use serde_json::{Value, json};

use super::{Conductor, ConductorError, leaves_no_work};
use crate::conductor::position::Facts;
use crate::types::{CommitSha, JobId, TicketId};

/// The event a review or verify job that left the worktree dirty records:
/// review, behaviour review or verify job `job` ended (whatever its end) with
/// the worktree dirty, as `git status --porcelain` reports it, so the conductor
/// put it back at `head`, the head the job judged: tracked files reset and
/// untracked files that are not ignored deleted, ignored ones left
/// (`docs/design/pipeline.md` section 1, the `review` node). Of reviews that
/// ran side by side in a group, only the last to end writes it, for all of
/// them. `paths` names the
/// first 50 stray paths, tracked and untracked, and `count` all of them.
/// Written only when the worktree was dirty, with the job's end; nothing of
/// such a job is saved to the wip ref. A discard that fails writes nothing and
/// fails no job. The fold does not read it.
pub(crate) const WORKTREE_RESET: &str = "worktree.reset";

/// The most stray paths `worktree.reset` names; `count` gives them all.
pub(crate) const PATHS_SHOWN: usize = 50;

impl Conductor<'_> {
    /// Discard what review or verify job `job` left in the ticket's worktree,
    /// putting it at `on`, the head the job judged (the worktree's own head
    /// when it was given none), and record `worktree.reset` with the job's
    /// end when there was any. Called after every such job, whatever its
    /// outcome. A discard that fails fails no job: the worktree stays as the
    /// job left it, and the next step parks on it as before. While another
    /// such job of the ticket still runs nothing is touched: its files may be
    /// among these, and its own end resets them all.
    pub(super) fn reset_strays(
        &self,
        ticket: TicketId,
        job: JobId,
        on: Option<&CommitSha>,
    ) -> Result<(), ConductorError> {
        if self.others_review(ticket, job)? {
            return Ok(());
        }
        let Some(worktree) = Facts::fold(&self.events(ticket)?).worktree else {
            return Ok(());
        };
        let head = match on {
            Some(head) => Ok(head.clone()),
            None => self.git.current_head(&worktree),
        };
        // The record first, then the discard: once the files are gone their
        // paths cannot be found again, so a pass that stops between the two
        // must find the record written. A retry that finds the tree still
        // dirty writes it again.
        let recorded = head.and_then(|head| {
            let paths = self.git.stray_paths(&worktree)?;
            Ok((head, paths))
        });
        match recorded {
            Ok((_, paths)) if paths.is_empty() => {}
            Ok((head, paths)) => {
                let payload = reset_payload(job, &head, &paths);
                self.store
                    .append_held(self.held(ticket), WORKTREE_RESET, &payload)?;
                if let Err(error) = self.git.discard_strays(&worktree, &head) {
                    eprintln!(
                        "yardd: {ticket}: putting the worktree back after job {}: {error}",
                        job.0
                    );
                }
            }
            Err(error) => eprintln!(
                "yardd: {ticket}: putting the worktree back after job {}: {error}",
                job.0
            ),
        }
        Ok(())
    }

    /// Whether a review or verify job of the ticket other than `job` has
    /// not ended.
    pub(super) fn others_review(
        &self,
        ticket: TicketId,
        job: JobId,
    ) -> Result<bool, ConductorError> {
        let unfinished = self.store.unfinished_jobs(ticket)?;
        Ok(unfinished
            .iter()
            .any(|row| row.id != job && leaves_no_work(row.kind)))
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
