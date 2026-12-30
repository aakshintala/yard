//! Helpers shared across step groups and recovery of placed merge work.
//!
//! Edit this module for shared step helpers and placed merge recovery.

mod build;
mod check;
mod fix;
mod review;

use super::*;

impl Conductor<'_> {
    /// Recover a clean, saved multi-merge repair rejected by the old validator
    /// before a role's placement at check. Never replace work made since it.
    pub(super) fn recover_placed_merge(
        &self,
        ticket: TicketId,
        facts: &Facts,
        worktree: &Worktree,
        head: &CommitSha,
    ) -> Result<bool, ConductorError> {
        if facts.placed.as_deref() != Some("check")
            || facts.merge_repair.is_some()
            || self.git.changed(worktree)?
        {
            return Ok(false);
        }
        let events = self.store.events(ticket)?;
        let Some(placement) = events
            .iter()
            .rposition(|event| event.name == "ticket.placed")
        else {
            return Ok(false);
        };
        let jobs = self.store.jobs(ticket)?;
        let after = facts.placed_after.unwrap_or_else(|| {
            jobs.iter()
                .filter(|job| job.started_at <= events[placement].at)
                .map(|job| job.id)
                .max()
                .unwrap_or(JobId(0))
        });
        if jobs.iter().any(|job| job.id > after) {
            return Ok(false);
        }
        let Some(job) = jobs.iter().rev().find(|job| job.id <= after) else {
            return Ok(false);
        };
        if job.kind != JobKind::Fix || job.state != Some(JobState::Succeeded) {
            return Ok(false);
        }
        let Some(park) = events[..placement]
            .iter()
            .rposition(|event| event.name == "parked")
        else {
            return Ok(false);
        };
        let report = &events[park].payload;
        if report["reason"] != "merge_conflict"
            || !report["seen"]
                .as_str()
                .is_some_and(|seen| seen.contains("the repair made no merge commit"))
            || events[park + 1..placement]
                .iter()
                .any(|event| event.name != "unparked")
        {
            return Ok(false);
        }
        let Some(start) = events[..park]
            .iter()
            .rev()
            .find(|event| event.name == "merge.repair_started")
        else {
            return Ok(false);
        };
        let Some(main) = start.payload["main"].as_str() else {
            return Ok(false);
        };
        let Some(saved) = events[..park]
            .iter()
            .rev()
            .find(|event| event.name == WIP_SAVED && event.payload["after_job"] == job.id.0)
            .and_then(|event| event.payload["commit"].as_str())
        else {
            return Ok(false);
        };
        let saved = CommitSha(saved.to_string());
        let main = CommitSha(main.to_string());
        let Some((merge, _, true)) = self.repair_lineage(worktree, head, &main, &saved)? else {
            return Ok(false);
        };
        let current = self.git.current_head(worktree)?;
        if current != *head && current != saved {
            return Ok(false);
        }
        let first = self.merge_resolved(worktree, &merge)?;
        let (conflicted, differs, added, dropped) = match first {
            Some(Event::MergeResolved {
                conflicted,
                differs,
                added,
                dropped,
                ..
            }) => (conflicted, differs, added, dropped),
            _ => (Vec::new(), Vec::new(), 0, 0),
        };
        let resolved = Event::MergeResolved {
            commit: saved.clone(),
            conflicted,
            differs,
            added,
            dropped,
            full: Some(super::super::measure::Full::MultipleMerges),
            skipped: None,
            merge_commit: Some(merge.clone()),
            follow_ups: self.git.follow_up(worktree, &merge, &saved)?.commits,
        };
        let files: Vec<String> = start.payload["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|file| file.as_str().map(str::to_owned))
            .collect();
        let files = self.repair_marker_paths(worktree, &merge, &files)?;
        self.git.reset_keep(worktree, &saved)?;
        if !self.git.conflict_markers(worktree, &files)?.is_empty() {
            self.git.reset_keep(worktree, head)?;
            return Ok(false);
        }
        // A moved head invalidates earlier reviews. Full reviews cover every
        // repair resolution, including merges the old park could not record.
        self.append_merge_resolved(
            ticket,
            Event::WorktreeMoved { commit: saved },
            Some(resolved),
            Vec::new(),
            None,
        )?;
        Ok(true)
    }

    /// Main of `ticket`'s repo when the ticket carries the `fixes_main`
    /// mark and main is red; `None` otherwise, and then the normal rounds
    /// apply.
    pub(super) fn fixing_red_main(&self, ticket: &Ticket) -> Result<Option<RedMain>, PortError> {
        if !ticket.fixes_main {
            return Ok(None);
        }
        self.red_main(ticket)
    }

    /// While `ticket` fixes a red main, settle each open finding the
    /// reviewer did not mark `blocks_main` as a follow-up ticket, so only
    /// those go back to a fix (order.md, Amendment 2026-12-12). A `spec_gap`
    /// finding is deferred the same way; one marked `blocks_main` parks as
    /// any. Nothing is deferred while an open finding has the cause
    /// `environment`: that verify ran on a broken host and runs again. A
    /// finding of a review whose brief did not ask about red main (`unasked`)
    /// is not deferred: the reviewer never assessed `blocks_main`.
    /// How many findings it deferred.
    pub(super) fn defer_for_red_main(&self, ticket: &Ticket) -> Result<usize, Halt> {
        let open = self.store.open_findings(ticket.id)?;
        if open.is_empty() || self.fixing_red_main(ticket)?.is_none() {
            return Ok(0);
        }
        if open
            .iter()
            .any(|finding| finding.cause == crate::store::Cause::Environment)
        {
            return Ok(0);
        }
        let max = self.settings().title_max();
        let deferred: Vec<(FindingId, NewTicket)> = open
            .iter()
            .filter(|finding| !finding.blocks_main && !finding.unasked)
            .map(|finding| (finding.id, follow_up_ticket(ticket, finding, max)))
            .collect();
        if !deferred.is_empty() {
            self.store.defer_findings(
                self.held(ticket.id),
                &deferred,
                ticket.milestone.as_deref(),
            )?;
        }
        Ok(deferred.len())
    }
}

/// The names of the failed checks on a ready read; none on any other.
fn failed_names(pr: Option<&PrRead>) -> Vec<&str> {
    match pr {
        Some(PrRead::Ready(snapshot)) => snapshot
            .checks
            .iter()
            .filter(|check| check.state == CheckState::Failed)
            .map(|check| check.name.as_str())
            .collect(),
        _ => Vec::new(),
    }
}
