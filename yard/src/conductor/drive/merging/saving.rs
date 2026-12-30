//! Save a new merge of main and record its kept work atomically with the merge.

use super::*;

impl Conductor<'_> {
    /// Record `merged`, a merge of main this pass just made at the
    /// worktree's head, as `event` of the head from here on: `merged`, or
    /// `merged` amended with the branch's migrations renumbered after
    /// main's, each renumber recorded as `migration.renumbered` in the same
    /// transaction (t-542). Its `merge.resolved` is measured on `merged`:
    /// the renumber changes only versions, so the reviews it keeps or
    /// clears are the merge's.
    pub(in crate::conductor::drive) fn append_new_merge(
        &self,
        ticket: TicketId,
        worktree: &Worktree,
        before: &CommitSha,
        merged: &CommitSha,
        event: impl FnOnce(CommitSha) -> Event,
    ) -> Result<CommitSha, ConductorError> {
        let (head, renumbered) = self.renumber(worktree, merged, merged)?;
        let resolved = self
            .merge_resolved(worktree, merged)?
            .map(|resolved| resolved_at(resolved, &head));
        // A relocation restores the branch or WIP ref, not the event log's
        // head. Save before recording the merge so a host/path change cannot
        // silently replace this head with the pre-merge pushed commit.
        let kept = match self.git.save_wip(worktree) {
            Ok(_) => None,
            Err(save) => {
                let kept = if crate::conductor::refused_for_workflows(&save.to_string()).is_some() {
                    let repo = self.store.ticket(ticket)?.repo;
                    self.git.keep_refused_save(&repo, ticket, worktree)
                } else {
                    Err(save)
                };
                match kept {
                    Ok(commit) => Some(commit),
                    Err(error) => {
                        // `--keep`: a stopped job's work may lie uncommitted on the merge.
                        if let Err(reset) = self.git.reset_keep(worktree, before) {
                            return Err(PortError::Failed {
                                port: "git",
                                message: format!(
                                    "{error}; resetting the unsaved merge also failed: {reset}"
                                ),
                            }
                            .into());
                        }
                        return Err(error.into());
                    }
                }
            }
        };
        let event = event(head.clone());
        let mut extra = renumbered;
        let event = if let Event::WorkflowCheckCarried { .. } = &event {
            if resolved.is_none() && extra.is_empty() {
                extra.push(event);
            }
            Event::MainMerged {
                commit: head.clone(),
                carried: false,
            }
        } else {
            event
        };
        let mut rows = vec![row(&event)?];
        if let Some(resolved) = resolved {
            rows.push(row(&resolved)?);
        }
        for event in extra {
            rows.push(row(&event)?);
        }
        if let Some(commit) = kept {
            let after_job = self
                .store
                .jobs(ticket)?
                .into_iter()
                .rev()
                .find(|job| !is_reviewer(job.kind))
                .map(|job| job.id.0);
            rows.push((
                WIP_SAVED.to_string(),
                serde_json::json!({
                    "commit": commit.0, "after_job": after_job, "kept": true
                }),
            ));
        }
        self.store.append_held_all(self.held(ticket), &rows)?;
        Ok(head)
    }
}
