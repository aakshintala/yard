//! A conflict that waits for the overlapping ticket ahead
//! (conductor-holes.md section 4, "Overlap waits for the ticket ahead").

use super::*;
use crate::conductor::event::OverlapDone;

/// How many waits a chain of overlap waits is followed through, looking for
/// one that comes back to the ticket deciding: more than any repo has open.
const CHAIN_MAX: usize = 64;

/// The open overlap wait in a ticket's record: its last `merge.overlap_wait`
/// with no `merge.overlap_done` after it, and when it started.
struct OpenOverlap {
    behind: TicketId,
    files: Vec<String>,
    since: Timestamp,
}

/// The ticket's open overlap wait, if any.
fn open_overlap(rows: &[EventRow]) -> Option<OpenOverlap> {
    let last = rows
        .iter()
        .rev()
        .find(|row| row.name == "merge.overlap_wait" || row.name == "merge.overlap_done")?;
    match Event::from_row(last).ok()? {
        Event::MergeOverlapWait { behind, files } => Some(OpenOverlap {
            behind,
            files,
            since: last.at,
        }),
        _ => None,
    }
}

/// The wait a ticket behind `ahead` takes, at `step`.
fn overlap_wait(step: Step, ahead: TicketId, files: &[String]) -> Halt {
    Halt::Wait(
        step,
        Wait::Overlap(format!("waits for {ahead} ({})", files.join(", "))),
    )
}

/// A ticket that may be ahead of the one deciding, as it stands now.
struct Candidate {
    id: TicketId,
    passed: bool,
    pr: PrNumber,
    files: Vec<String>,
}

impl Conductor<'_> {
    /// Before the repair of a merge of main that conflicted in `files`, left
    /// in progress in `worktree` at `step`: whether an open ticket ahead
    /// changes one of them. `Ok` when the repair goes on: no such ticket, or
    /// the ticket's open overlap wait just ended (recorded with its reason).
    /// Otherwise the merge is dropped and the ticket waits, its wait recorded
    /// as `merge.overlap_wait` when it starts.
    pub(super) fn overlap_gate(
        &self,
        ticket: TicketId,
        step: Step,
        worktree: &Worktree,
        files: &[String],
    ) -> Result<(), Halt> {
        // A wait that ended is recorded, and this conflict goes through the
        // rule afresh: the ticket it waited for has merged, closed or
        // parked, or is passed over once for its timeout.
        let mut timed_out = None;
        if let Some(open) = open_overlap(&self.store.events(ticket)?) {
            let Some(reason) = self.overlap_end(&open)? else {
                self.git.abort_merge(worktree)?;
                return Err(overlap_wait(step, open.behind, &open.files));
            };
            self.append(ticket, &Event::MergeOverlapDone { reason })?;
            if reason == OverlapDone::Timeout {
                timed_out = Some(open.behind);
            }
        }
        let Some((ahead, overlap)) = self.overlap_ahead(ticket, files, timed_out)? else {
            return Ok(());
        };
        self.git.abort_merge(worktree)?;
        let event = Event::MergeOverlapWait {
            behind: ahead,
            files: overlap.clone(),
        };
        self.append(ticket, &event)?;
        Err(overlap_wait(step, ahead, &overlap))
    }

    /// Why `open` ends now, if it does: the ticket ahead merged, closed or
    /// parked, or the repo's `overlap_wait_minutes` passed. A ticket ahead
    /// whose CI failed and whose fix runs is not stalled: only the timeout
    /// ends the wait for it.
    fn overlap_end(&self, open: &OpenOverlap) -> Result<Option<OverlapDone>, ConductorError> {
        let ahead = self.store.ticket(open.behind)?;
        let facts = Facts::fold(&self.events(open.behind)?);
        if facts.merged {
            return Ok(Some(OverlapDone::Merged));
        }
        if ahead.state == TicketState::Closed || facts.finished || facts.close_reason.is_some() {
            return Ok(Some(OverlapDone::Closed));
        }
        if self.store.parked(open.behind)? {
            return Ok(Some(OverlapDone::Parked));
        }
        let waited = u64::try_from(self.store.now().0 - open.since.0).unwrap_or(0);
        if waited >= u64::try_from(self.config().overlap_wait.as_millis()).unwrap_or(u64::MAX) {
            return Ok(Some(OverlapDone::Timeout));
        }
        Ok(None)
    }

    /// The open ticket of the same repo ahead of `ticket` whose branch
    /// changes, against main, one of `files` that `generated` does not
    /// match, with those files. Ahead: it has passed every review node and
    /// `ticket` has not, or, when both or neither have, its PR opened first.
    /// Of several, the one furthest ahead. A ticket whose own overlap waits
    /// lead back to `ticket` is never ahead of it, so no two wait on each
    /// other; nor is `passed_over`, whose wait just timed out.
    fn overlap_ahead(
        &self,
        ticket: TicketId,
        files: &[String],
        passed_over: Option<TicketId>,
    ) -> Result<Option<(TicketId, Vec<String>)>, ConductorError> {
        let generated = self.generated_files(files);
        let conflicted: Vec<&String> = files
            .iter()
            .filter(|file| !generated.contains(file))
            .collect();
        if conflicted.is_empty() {
            return Ok(None);
        }
        let me = self.store.ticket(ticket)?;
        let mine = Facts::fold(&self.events(ticket)?);
        let passed = |ticket: &Ticket, facts: &Facts| {
            self.config
                .pipelines
                .for_kind(ticket.kind)
                .reviews_passed(facts)
        };
        let my_passed = passed(&me, &mine);
        let mut ahead: Vec<Candidate> = Vec::new();
        for other in self.store.list_tickets()? {
            if other.id == ticket
                || Some(other.id) == passed_over
                || other.repo != me.repo
                || other.state != TicketState::Open
            {
                continue;
            }
            let facts = Facts::fold(&self.events(other.id)?);
            let (Some(pr), Some(_), Some(worktree)) = (facts.pr, &facts.pushed, &facts.worktree)
            else {
                continue;
            };
            if facts.merged || facts.finished || facts.close_reason.is_some() {
                continue;
            }
            let other_passed = passed(&other, &facts);
            let is_ahead = match (other_passed, my_passed) {
                (true, false) => true,
                (false, true) => false,
                _ => mine.pr.is_none_or(|mine| pr < mine),
            };
            if !is_ahead || self.store.parked(other.id)? || self.waits_on(other.id, ticket)? {
                continue;
            }
            // A worktree that cannot be read now is no overlap: the repair
            // goes on, as H4 has it.
            let Ok(changed) = self.git.changed_paths(worktree) else {
                continue;
            };
            let overlap: Vec<String> = conflicted
                .iter()
                .filter(|file| changed.contains(file))
                .map(|file| file.to_string())
                .collect();
            if !overlap.is_empty() {
                ahead.push(Candidate {
                    id: other.id,
                    passed: other_passed,
                    pr,
                    files: overlap,
                });
            }
        }
        let first = ahead
            .into_iter()
            .min_by_key(|candidate| (!candidate.passed, candidate.pr));
        Ok(first.map(|candidate| (candidate.id, candidate.files)))
    }

    /// Whether `from`'s chain of open overlap waits comes to `to`.
    fn waits_on(&self, from: TicketId, to: TicketId) -> Result<bool, ConductorError> {
        let mut at = from;
        for _ in 0..CHAIN_MAX {
            match open_overlap(&self.store.events(at)?) {
                Some(open) if open.behind == to => return Ok(true),
                Some(open) => at = open.behind,
                None => return Ok(false),
            }
        }
        Ok(false)
    }
}
