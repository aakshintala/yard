//! A conflict that waits for the overlapping ticket ahead
//! (conductor-holes.md section 4, "Overlap waits for the ticket ahead").

use super::*;
use crate::conductor::event::OverlapDone;

/// How many waits a chain of overlap waits is followed through, looking for
/// one that comes back to the ticket deciding: more than any repo has open.
const CHAIN_MAX: usize = 64;
/// A failed check must remain untouched for an hour before it stops a wait.
const STALE_FAILURE_MS: i64 = 60 * 60 * 1000;

/// The events that say whether a failed check has been left untouched.
const CHECKS: [&str; 4] = [
    "wait_ci.failed",
    "push.done",
    "wait_ci.rerun",
    "wait_ci.done",
];

/// The events that open and end an overlap wait.
const OVERLAP: [&str; 2] = ["merge.overlap_wait", "merge.overlap_done"];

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
    // A row that does not parse is logged and counted: no open wait read.
    match crate::conductor::event_read::lenient_one(last)? {
        Event::MergeOverlapWait { behind, files } => Some(OpenOverlap {
            behind,
            files,
            since: last.at,
        }),
        _ => None,
    }
}

/// Whether a ticket's record leaves an overlap wait open, whatever its stored
/// wait says now (t-1383).
pub(crate) fn overlap_open(rows: &[EventRow]) -> bool {
    open_overlap(rows).is_some()
}

/// Whether `ticket`'s overlap wait still stands: it is open and has no
/// reason to end. The dispatcher asks this of a ticket that waits without a
/// lane, so the one whose wait ended takes a lane again before its pass
/// (worker.md section 6a).
pub(crate) fn overlap_stands(
    store: &Store,
    config: &crate::config::Config,
    ticket: TicketId,
    wait: Duration,
) -> Result<bool, StoreError> {
    let rows = store.counting(store.events_named(ticket, &OVERLAP)?)?;
    let Some(open) = open_overlap(&rows) else {
        return Ok(false);
    };
    let me = store.ticket(ticket)?;
    let mine = crate::conductor::event_read::lenient_facts(store, ticket)?;
    let passed = config
        .repo_pipelines(&me.repo)
        .for_kind(me.kind)
        .reviews_passed(&mine);
    let ahead = crate::conductor::event_read::lenient_facts(store, open.behind)?;
    let checks = store.events_named(open.behind, &CHECKS)?;
    Ok(end_reason(store, &open, &ahead, &checks, passed, wait)?.is_none())
}

/// Whether the latest failure has aged an hour without a push, rerun or pass.
fn stale_failure(rows: &[EventRow], now: Timestamp) -> bool {
    let Some(row) = rows
        .iter()
        .rev()
        .find(|row| CHECKS.contains(&row.name.as_str()))
    else {
        return false;
    };
    row.name == "wait_ci.failed" && now.0.saturating_sub(row.at.0) >= STALE_FAILURE_MS
}

/// Why `open` ends now: merged, closed, parked, stale failure, then timeout.
fn end_reason(
    store: &Store,
    open: &OpenOverlap,
    facts: &Facts,
    rows: &[EventRow],
    passed: bool,
    wait: Duration,
) -> Result<Option<OverlapDone>, StoreError> {
    let ahead = store.ticket(open.behind)?;
    if facts.merged {
        return Ok(Some(OverlapDone::Merged));
    }
    if ahead.state == TicketState::Closed || facts.finished || facts.close_reason.is_some() {
        return Ok(Some(OverlapDone::Closed));
    }
    if store.parked(open.behind)? {
        return Ok(Some(OverlapDone::Parked));
    }
    if passed && stale_failure(rows, store.now()) {
        return Ok(Some(OverlapDone::Failed));
    }
    let waited = u64::try_from(store.now().0 - open.since.0).unwrap_or(0);
    if waited >= u64::try_from(wait.as_millis()).unwrap_or(u64::MAX) {
        return Ok(Some(OverlapDone::Timeout));
    }
    Ok(None)
}

/// The wait a ticket behind `ahead` takes, at `step`.
fn overlap_wait(step: Step, ahead: TicketId, files: &[String]) -> Halt {
    Halt::Wait(step, overlap_on(ahead, files))
}

/// What a ticket waiting for `ahead` over `files` waits on.
fn overlap_on(ahead: TicketId, files: &[String]) -> Wait {
    Wait::Overlap(format!("waits for {ahead} ({})", files.join(", ")))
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
        // A wait that ended was recorded before this merge (`settle_overlap`).
        // However it ended (the ticket ahead merged, closed or parked, or the
        // timeout passed, or its checks went stale) the repair follows at once,
        // with no other ticket picked to wait for. A later conflict goes
        // through the rule again; stale failures can exceed the N-1 bound.
        let [wait, done] = OVERLAP;
        let names = [wait, done, "merge.repair_started"];
        let record = self.store.newest_named(ticket, &names, i64::MAX)?;
        if let Some(open) = open_overlap(&record) {
            self.git.abort_merge(worktree)?;
            return Err(overlap_wait(step, open.behind, &open.files));
        }
        let last = record.iter().rev().find(|row| {
            matches!(
                row.name.as_str(),
                "merge.overlap_done" | "merge.repair_started"
            )
        });
        if last.is_some_and(|row| row.name == "merge.overlap_done") {
            return Ok(());
        }
        let Some((ahead, overlap)) = self.overlap_ahead(ticket, files, worktree)? else {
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

    /// What a read of no checks at `step` becomes for a ticket in an overlap
    /// wait, after ending the wait if it ends now. GitHub starts no run on
    /// its conflicting PR and the ticket does not merge main on purpose, so
    /// no CI-missing timer runs while it waits (t-991). While the wait is
    /// open the position is that wait. When it ends on this read the ticket
    /// goes on to merge main, as a conflict read would: its PR still reads
    /// as no checks, and a window restarted there would run out into the
    /// `ci_missing` park the wait held off. `None`: no overlap wait.
    pub(super) fn overlap_holds(
        &self,
        ticket: TicketId,
        step: Step,
    ) -> Result<Option<Position>, ConductorError> {
        if self.settle_overlap(ticket)? {
            return Ok(Some(Position::Run(Step::MergeMain)));
        }
        Ok(self.kept_overlap(ticket)?.map(|open| Position::Wait {
            step,
            on: overlap_on(open.behind, &open.files),
        }))
    }

    /// Before a merge of main: end the ticket's open overlap wait when the
    /// ticket ahead has merged, closed, parked or failed checks for an hour,
    /// or the timeout has passed,
    /// recording `merge.overlap_done` whether or not the merge then
    /// conflicts. Whether it ended now.
    pub(super) fn settle_overlap(&self, ticket: TicketId) -> Result<bool, ConductorError> {
        if let Some(open) = self.kept_overlap(ticket)?
            && let Some(reason) = self.overlap_end(ticket, &open)?
        {
            self.append(ticket, &Event::MergeOverlapDone { reason })?;
            return Ok(true);
        }
        Ok(false)
    }

    /// Why `open` ends now, if it does ([`end_reason`]).
    fn overlap_end(
        &self,
        ticket: TicketId,
        open: &OpenOverlap,
    ) -> Result<Option<OverlapDone>, ConductorError> {
        let me = self.store.ticket(ticket)?;
        let passed = self
            .started()
            .pipelines()
            .for_kind(me.kind)
            .reviews_passed(&self.recorded_facts(ticket)?);
        let facts = self.recorded_facts(open.behind)?;
        let rows = self.store.events_named(open.behind, &CHECKS)?;
        Ok(end_reason(
            self.store,
            open,
            &facts,
            &rows,
            passed,
            self.settings().overlap_wait(),
        )?)
    }

    /// The open ticket of the same repo ahead of `ticket` whose branch
    /// changes, against main, one of `files` that `generated` does not
    /// match, with those files. Ahead: it has passed every review node and
    /// `ticket` has not, or, when both or neither have, its PR opened first.
    /// Of several, the one furthest ahead. A ticket whose own overlap waits
    /// lead back to `ticket` is never ahead of it, so no two wait on each
    /// other. A candidate's files are those of its pushed commits, read in
    /// `worktree`, not of its local worktree; a read that fails is an error,
    /// not an absence of overlap.
    fn overlap_ahead(
        &self,
        ticket: TicketId,
        files: &[String],
        worktree: &Worktree,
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
        let mine = self.recorded_facts(ticket)?;
        let passed = |ticket: &Ticket, facts: &Facts| {
            self.started()
                .pipelines()
                .for_kind(ticket.kind)
                .reviews_passed(facts)
        };
        let my_passed = passed(&me, &mine);
        let mut ahead: Vec<Candidate> = Vec::new();
        for other in self.store.list_tickets()? {
            if other.id == ticket || other.repo != me.repo || other.state != TicketState::Open {
                continue;
            }
            let facts = self.recorded_facts(other.id)?;
            if my_passed
                && stale_failure(
                    &self.store.events_named(other.id, &CHECKS)?,
                    self.store.now(),
                )
            {
                continue;
            }
            let (Some(pr), Some(pushed)) = (facts.pr, &facts.pushed) else {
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
            let changed = self.git.pushed_paths(worktree, &pushed.0)?;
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

    /// [`open_overlap`] of `ticket`, read from its newest wait and end alone.
    fn kept_overlap(&self, ticket: TicketId) -> Result<Option<OpenOverlap>, StoreError> {
        let rows = self.store.newest_named(ticket, &OVERLAP, i64::MAX)?;
        Ok(open_overlap(&rows))
    }

    /// Whether `from`'s chain of open overlap waits comes to `to`.
    fn waits_on(&self, from: TicketId, to: TicketId) -> Result<bool, ConductorError> {
        let mut at = from;
        for _ in 0..CHAIN_MAX {
            match self.kept_overlap(at)? {
                Some(open) if open.behind == to => return Ok(true),
                Some(open) => at = open.behind,
                None => return Ok(false),
            }
        }
        Ok(false)
    }
}
