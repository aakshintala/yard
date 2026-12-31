//! A red main's fix ahead of other PRs' CI (`docs/design/ci-throughput.md`,
//! section 6): when the fix's required checks have waited for a runner past
//! `fix_cancel_after_secs`, the fix's pass cancels other tickets' runs, least
//! finished first, and the victim's own pass asks for each again once the
//! fix's jobs have all started.

use super::*;
use crate::conductor::{CI_CANCELLED_FOR_FIX, CI_REQUEUED};
use crate::ports::github::reader::reading;
use std::collections::BTreeMap;

use serde_json::Value;

use crate::ports::github::{ActiveRun, RunAttempt};
use crate::store::TicketState;

/// A run the fix may cancel: another ticket's, with how far along its
/// workflow's median it has run.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Candidate {
    pub(crate) run: RunAttempt,
    /// The ticket whose branch it runs on.
    pub(crate) ticket: TicketId,
    /// That ticket is a `fixes_main` one: never cancelled for another fix.
    pub(crate) fixes_main: bool,
    /// Its time run over its workflow's median; `None` when no median is
    /// known, and such a run is never cancelled.
    pub(crate) done: Option<f64>,
    /// What of its workflow's median it had still to run: the time a runner
    /// it frees saves the fix, at most (measure 8 of section 7).
    pub(crate) left_secs: Option<u64>,
}

/// The runs to cancel for a fix that needs `needed` runners: the least
/// finished first, none of another fix, none with no median and none past
/// `max_fraction` of it.
pub(super) fn choose_cancels(
    candidates: &[Candidate],
    needed: usize,
    max_fraction: f64,
) -> Vec<Candidate> {
    let mut open: Vec<(f64, &Candidate)> = candidates
        .iter()
        .filter(|candidate| !candidate.fixes_main)
        .filter_map(|candidate| candidate.done.map(|done| (done, candidate)))
        .filter(|(done, _)| *done <= max_fraction)
        .collect();
    open.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.run.run.cmp(&b.1.run.run)));
    open.into_iter()
        .take(needed)
        .map(|(_, candidate)| candidate.clone())
        .collect()
}

/// How far `run` is along its workflow's median at `now`.
pub(super) fn done_at(run: &ActiveRun, now: Timestamp) -> Option<f64> {
    let median = run.median_secs.filter(|secs| *secs > 0)?;
    let ran = (now.0 - run.started_at.0).max(0) as f64 / 1000.0;
    Some(ran / median as f64)
}

impl Conductor<'_> {
    /// The fix's side: cancel other tickets' runs for `fix` when its
    /// `needed` required checks have been queued since `since` for more than
    /// `fix_cancel_after_secs`. Runs already cancelled for it in this
    /// stretch count toward what it needs.
    pub(super) fn cancel_for_fix(
        &self,
        fix: &Ticket,
        since: Timestamp,
        needed: usize,
    ) -> Result<(), ConductorError> {
        let limits = self.settings().fix_cancel();
        let now = self.store.now();
        if needed == 0
            || now.0 - since.0 < i64::try_from(limits.after_secs * 1000).unwrap_or(i64::MAX)
        {
            return Ok(());
        }
        let effective = self.store.effective_priorities()?;
        let is_fix = |id: TicketId| {
            effective
                .get(&id)
                .is_some_and(|e| e.fixes_main_at.is_some())
        };
        if !is_fix(fix.id) {
            return Ok(());
        }
        let fix_name = fix.id.to_string();
        let done_already = self
            .store
            .events_since(since)?
            .iter()
            .filter(|row| row.name == CI_CANCELLED_FOR_FIX && row.payload["for"] == fix_name)
            .count();
        let needed = needed.saturating_sub(done_already);
        if needed == 0 {
            return Ok(());
        }
        // The branch of each other open ticket of the repo: only a lane's
        // run is cancelled, never main's or one yard does not own.
        let mut owners = BTreeMap::new();
        for ticket in self.store.list_tickets()? {
            if ticket.id == fix.id || ticket.repo != fix.repo || ticket.state != TicketState::Open {
                continue;
            }
            if let Some(worktree) = self.recorded_facts(ticket.id)?.worktree {
                owners.insert(
                    worktree.branch,
                    (ticket.id, ticket.fixes_main || is_fix(ticket.id)),
                );
            }
        }
        let github = self.code_host.for_ticket(fix.id);
        let candidates: Vec<Candidate> = github
            .active_runs(&fix.repo)?
            .iter()
            .filter_map(|run| {
                let (ticket, fixes_main) = *owners.get(&run.branch)?;
                Some(Candidate {
                    run: run.run,
                    ticket,
                    fixes_main,
                    done: done_at(run, now),
                    left_secs: run.median_secs.map(|median| {
                        let ran = u64::try_from((now.0 - run.started_at.0) / 1000).unwrap_or(0);
                        median.saturating_sub(ran)
                    }),
                })
            })
            .collect();
        for chosen in choose_cancels(&candidates, needed, limits.max_fraction.0) {
            // The record comes first, so a stop between it and GitHub's
            // answer leaves the run owed its requeue, never a cancelled run
            // judged as a failure. Only a definite refusal ends the debt.
            let payload = json!({
                "run": chosen.run.run,
                "attempt": chosen.run.attempt,
                "for": fix_name,
                "saved_secs": chosen.left_secs,
            });
            self.store
                .append_event(chosen.ticket, CI_CANCELLED_FOR_FIX, &payload)?;
            let cancelled = match github.cancel_run(&fix.repo, chosen.run) {
                Ok(cancelled) => cancelled,
                Err(error) if crate::ports::github::is_cancel_refused(&error) => {
                    let mut refused = payload.clone();
                    refused["reason"] = json!("cancel refused");
                    self.store
                        .append_event(chosen.ticket, CI_REQUEUED, &refused)?;
                    return Err(error.into());
                }
                Err(error) => return Err(error.into()),
            };
            if cancelled != chosen.run {
                // Rerun since it was listed: the attempt GitHub cancelled is
                // the one that gives no verdict.
                // The moved attempt is recorded first: a stop between the
                // two writes leaves both owed, one extra rerun and no
                // verdict taken from a cancelled run.
                let mut moved = payload.clone();
                moved["attempt"] = json!(cancelled.attempt);
                self.store
                    .append_event(chosen.ticket, CI_CANCELLED_FOR_FIX, &moved)?;
                self.store
                    .append_event(chosen.ticket, CI_REQUEUED, &payload)?;
            }
        }
        Ok(())
    }

    /// The victim's side: ask again for each of its runs cancelled for a fix
    /// once that fix's jobs have all started (its queue stretch ended), it
    /// closed, or it no longer fixes a red main. Each is asked once, recorded
    /// as `ci.requeued`.
    pub(super) fn requeue_for_fix(&self, ticket: &Ticket) -> Result<(), ConductorError> {
        let rows = self
            .store
            .events_named(ticket.id, &[CI_REQUEUED, CI_CANCELLED_FOR_FIX])?;
        let requeued = |run: &Value| {
            rows.iter().any(|row| {
                row.name == CI_REQUEUED
                    && row.payload["run"] == run["run"]
                    && row.payload["attempt"] == run["attempt"]
            })
        };
        let owed: Vec<&Value> = rows
            .iter()
            .filter(|row| row.name == CI_CANCELLED_FOR_FIX)
            .map(|row| &row.payload)
            .filter(|payload| !requeued(payload))
            .collect();
        if owed.is_empty() {
            return Ok(());
        }
        let effective = self.store.effective_priorities()?;
        let github = self.code_host.for_ticket(ticket.id);
        let facts = self.recorded_facts(ticket.id)?;
        for payload in owed {
            // The rerun endpoint takes the run alone; an event written before
            // it recorded `attempt` is requeued all the same (t-913).
            let Some(id) = payload["run"].as_i64() else {
                continue;
            };
            let run = RunAttempt {
                run: id,
                attempt: payload["attempt"]
                    .as_u64()
                    .and_then(|attempt| u32::try_from(attempt).ok())
                    .unwrap_or(1),
            };
            let fix = payload["for"]
                .as_str()
                .and_then(|fix| fix.parse::<TicketId>().ok());
            let waits = match fix {
                Some(fix) => {
                    effective
                        .get(&fix)
                        .is_some_and(|e| e.fixes_main_at.is_some())
                        && self.store.ticket(fix)?.state == TicketState::Open
                        && !self.store.parked(fix)?
                        && self.queue_stretch_head(fix)?.is_some()
                }
                None => false,
            };
            if waits {
                continue;
            }
            // A run id identifies a fixed head. List the live PR head's runs
            // before rerunning so an old run cannot cancel the new head's CI.
            let Some(pr) = facts.pr else {
                continue;
            };
            let _reading = reading("conductor::requeue_for_fix");
            let head = github.fetch_pr(&ticket.repo, pr)?.head;
            let runs = github.commit_runs(&ticket.repo, &head.0)?;
            let Some(current) = runs.iter().find(|candidate| candidate.run.run == run.run) else {
                let mut ended = payload.clone();
                ended["reason"] = json!("run is not on the PR head");
                self.store.append_event(ticket.id, CI_REQUEUED, &ended)?;
                continue;
            };
            if current.run.attempt > run.attempt
                || (current.status == "completed"
                    && current.conclusion.as_deref() == Some("success"))
            {
                self.store.append_event(ticket.id, CI_REQUEUED, payload)?;
                continue;
            }
            if let Some(cache) = github.main_run_cache() {
                cache.forget(&ticket.repo, &head.0);
            }
            let answer = github.rerun_run(&ticket.repo, run);
            if let Some(cache) = github.main_run_cache() {
                cache.forget(&ticket.repo, &head.0);
            }
            answer?;
            self.store.append_event(ticket.id, CI_REQUEUED, payload)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(run: i64, done: Option<f64>, fixes_main: bool) -> Candidate {
        Candidate {
            run: RunAttempt { run, attempt: 1 },
            ticket: TicketId(run),
            fixes_main,
            done,
            left_secs: None,
        }
    }

    fn runs(chosen: &[Candidate]) -> Vec<i64> {
        chosen.iter().map(|candidate| candidate.run.run).collect()
    }

    #[test]
    fn a_run_past_the_fraction_is_not_cancelled() {
        let candidates = [
            candidate(1, Some(0.8), false),
            candidate(2, Some(0.51), false),
            candidate(3, Some(0.2), false),
        ];
        assert_eq!(runs(&choose_cancels(&candidates, 3, 0.5)), vec![3]);
    }

    #[test]
    fn two_main_fixes_do_not_cancel_each_other() {
        let candidates = [
            candidate(1, Some(0.1), true),
            candidate(2, Some(0.3), false),
        ];
        assert_eq!(runs(&choose_cancels(&candidates, 2, 0.5)), vec![2]);
        let only_fixes = [candidate(1, Some(0.0), true)];
        assert!(choose_cancels(&only_fixes, 1, 0.5).is_empty());
    }

    #[test]
    fn the_least_finished_go_first_and_no_more_than_needed() {
        let candidates = [
            candidate(1, Some(0.4), false),
            candidate(2, Some(0.1), false),
            candidate(3, None, false),
            candidate(4, Some(0.2), false),
        ];
        assert_eq!(runs(&choose_cancels(&candidates, 2, 0.5)), vec![2, 4]);
    }

    #[test]
    fn a_run_is_along_its_median_by_its_time_run() {
        let run = ActiveRun {
            run: RunAttempt { run: 1, attempt: 1 },
            branch: "yard/t-1".to_string(),
            started_at: Timestamp(0),
            median_secs: Some(600),
        };
        assert_eq!(done_at(&run, Timestamp(300_000)), Some(0.5));
        let unknown = ActiveRun {
            median_secs: None,
            ..run
        };
        assert_eq!(done_at(&unknown, Timestamp(300_000)), None);
    }
}
