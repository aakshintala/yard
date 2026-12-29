//! A merge call that errors with no clear refusal (a timeout, a dropped
//! connection, a 5xx) may still have merged: GitHub can take the request
//! and finish it after the answer is lost. The PR's state is read back
//! while the repo's merge lock is still held, so no other ticket checks and
//! merges against a main that is about to move (t-565, D-565-1).
//!
//! - Merged: the merge is recorded, and only then is the lock released.
//! - Open: nothing merged yet; the lock is released, the pass ends as a
//!   wait and the merge is tried again. The request stays unresolved: it may
//!   still land, so work that adds commits moves the head first
//!   (`move_head.rs`, t-1847).
//! - Closed and not merged: the lock is released and the ticket parks
//!   `pr_closed`, as any PR closed without merging does.
//! - No answer: the lock is kept, its lease renewed, and the read tried
//!   again after 5s, 10s, 20s, then every 60s. After 10 minutes the ticket
//!   parks `job_failed` at the merge step with [`MERGE_UNKNOWN`], and the
//!   lock is released only once that park is recorded. The ticket's next
//!   pass reads the PR before any step, as every pass does, so it takes no
//!   merge step until GitHub answers.
//!
//! A 403 for a PR that changes a workflow file is a clear refusal no retry
//! cures: the ticket parks `merge_workflow` at once (t-909).

use crate::ports::github::reader::reading;
use std::time::Duration;

use super::{Conductor, Facts, Halt, MergeLock, merge_lock_wait};
use crate::conductor::event::Event;
use crate::conductor::step::{ParkReason, ParkReport, Step, Wait};
use crate::ports::PortError;
use crate::ports::github::{GitHub, PrSnapshot, PrState, Squash};
use crate::store::Ticket;
use crate::types::{CommitSha, PrNumber};

/// The park's detail when GitHub never answered the read-back.
pub(crate) const MERGE_UNKNOWN: &str = "merge state unknown: GitHub did not answer the read-back";

/// The waits between read-backs that fail: then every 60s.
const BACKOFF: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(20),
];
const EVERY: Duration = Duration::from_secs(60);

/// Extra tries to write the unknown-outcome park while the lock is kept.
const PARK_TRIES: u32 = 5;

/// How long the read-back is tried before the outcome is parked unknown.
const BOUND: Duration = Duration::from_secs(10 * 60);

/// Whether a merge call's error leaves its outcome unknown: GitHub refused
/// nothing in words, so it may have merged.
pub(super) fn unanswered(error: &PortError) -> bool {
    matches!(
        error,
        PortError::Failed { .. } | PortError::RateLimited { .. } | PortError::Unknown { .. }
    )
}

/// How long a pass waits after a merge that got no answer and did not read
/// merged: as after any call an outage failed.
const AGAIN: Duration = Duration::from_secs(60);

/// The halt of a merge call that failed with `error` and did not merge: a
/// merge with no answer is a wait, for the ticket is fine (#172).
fn not_merged(error: PortError) -> Halt {
    match error {
        PortError::Unknown { .. } => Halt::Wait(Step::Merge, Wait::RateLimited(AGAIN)),
        error => error.into(),
    }
}

impl Conductor<'_> {
    /// Record `merge.sent`, ask GitHub to merge `pr` at `head`, and give
    /// [`Conductor::merge_result`]. Nothing is sent when the record fails.
    #[inline(never)]
    pub(super) fn send_merge(
        &self,
        ticket: &Ticket,
        pr: PrNumber,
        head: &CommitSha,
        squash: &Squash,
        facts: &Facts,
        lock: Option<&MergeLock<'_>>,
    ) -> Result<CommitSha, Halt> {
        let github = self.code_host.for_ticket(ticket.id);
        // A merge yard holds is not sent, and leaves no record.
        if let Err(held) = github.merge_held(&ticket.repo, pr) {
            return self.merge_result(ticket, pr, head, facts, lock, Err(held));
        }
        let sent = Event::MergeSent {
            pr,
            head: head.clone(),
        };
        self.append(ticket.id, &sent)?;
        let merged = match lock {
            Some(lock) => github.merge_unless_lost(&ticket.repo, pr, head, squash, &lock.watch()),
            None => github.merge(&ticket.repo, pr, head, squash),
        };
        // Any error but `Unknown` says this request did not merge: it was
        // refused, or never sent. An earlier one with no answer stays.
        if let Err(error) = &merged
            && !matches!(error, PortError::Unknown { .. })
        {
            let answered = Event::MergeAnswered {
                pr,
                head: head.clone(),
            };
            self.append(ticket.id, &answered)?;
        }
        self.merge_result(ticket, pr, head, facts, lock, merged)
    }

    /// The merge call's result: the merge commit, or the halt the step ends
    /// with. Kept apart from `step`, whose frame is at its stack limit.
    pub(super) fn merge_result(
        &self,
        ticket: &Ticket,
        pr: PrNumber,
        head: &CommitSha,
        facts: &Facts,
        lock: Option<&MergeLock<'_>>,
        merged: Result<CommitSha, PortError>,
    ) -> Result<CommitSha, Halt> {
        match merged {
            Err(PortError::LockLost { .. }) => {
                let lease = self.settings().merge_lock_lease();
                Err(merge_lock_wait(&ticket.repo, ticket.id, lease))
            }
            Err(PortError::NotMergeable { message, .. }) => {
                let event = Event::MergeRefused {
                    commit: head.clone(),
                    message: message.clone(),
                    count: facts.merge_refusals + 1,
                };
                self.append(ticket.id, &event)?;
                Err(Halt::Wait(Step::Merge, Wait::MergeRefused(message)))
            }
            // Not retried: no pass can merge it while the App lacks
            // `workflows`, which it is never given (t-909, D-909-1).
            Err(PortError::WorkflowRefused { message, .. }) => Err(Halt::Park(
                self.workflow_merge_park(ticket, pr, head, &message),
            )),
            // No clear refusal: read the PR back under the lock (t-565).
            Err(error) if unanswered(&error) => match lock {
                Some(held) => self.read_back_merge(ticket, pr, held, error),
                None => Err(not_merged(error)),
            },
            merged => Ok(merged?),
        }
    }

    /// The `merge_workflow` park of `pr`, whose merge at `head` GitHub
    /// refused with `message`: how to merge it by hand, with the head
    /// pinned, and that an unpark then finishes the ticket.
    fn workflow_merge_park(
        &self,
        ticket: &Ticket,
        pr: PrNumber,
        head: &CommitSha,
        message: &str,
    ) -> ParkReport {
        let method = self.started().merge_method().as_str();
        ParkReport {
            step: Step::Merge,
            reason: ParkReason::MergeWorkflow,
            seen: format!(
                "GitHub refused yard's merge of PR #{pr}: it changes a workflow file, and \
                 yard's App has no `workflows` permission. Merge it by hand at the reviewed \
                 head with `gh pr merge {pr} --repo {repo} --{method} --match-head-commit \
                 {head}`, then `yard unpark {id}`: the merge pass runs again and finishes \
                 the ticket once the PR is merged.\nGitHub said: {message}",
                repo = ticket.repo,
                id = ticket.id,
            ),
            logs: Vec::new(),
        }
    }

    /// Read `pr` back after its merge call failed with `error`, under
    /// `lock`, which the caller releases when this returns. The merge
    /// commit when the PR merged; otherwise the halt the pass ends with,
    /// a park already recorded when the outcome is unknown.
    pub(super) fn read_back_merge(
        &self,
        ticket: &Ticket,
        pr: PrNumber,
        lock: &MergeLock<'_>,
        error: PortError,
    ) -> Result<CommitSha, Halt> {
        let github = self.code_host.for_ticket(ticket.id);
        // The bound runs on the store's clock, reads included.
        let deadline = self.store.now().plus(BOUND);
        let mut tries = 0;
        loop {
            // Each read gets what is left of the bound, no more.
            let now = self.store.now();
            if now >= deadline {
                break;
            }
            let left = Duration::from_millis((deadline.0 - now.0).max(0) as u64);
            let _reading = reading("conductor::read_back_merge");
            match github.fetch_pr_within(&ticket.repo, pr, left) {
                Ok(PrSnapshot {
                    state: PrState::Merged,
                    merge_commit: Some(commit),
                    ..
                }) => return Ok(commit),
                // Merged, with no merge commit shown yet: still unknown.
                Ok(PrSnapshot {
                    state: PrState::Merged,
                    ..
                }) => {}
                Ok(PrSnapshot {
                    state: PrState::Open,
                    ..
                }) => return Err(not_merged(error)),
                Ok(PrSnapshot {
                    state: PrState::Closed,
                    ..
                }) => {
                    return Err(Halt::Park(ParkReport {
                        step: Step::Merge,
                        reason: ParkReason::PrClosed,
                        seen: "the pull request was closed without merging".to_string(),
                        logs: Vec::new(),
                    }));
                }
                Err(read) => eprintln!(
                    "yardd: reading {}'s PR #{} back after its merge call failed ({error}): {read}",
                    ticket.id, pr.0
                ),
            }
            // A slow read counts against the bound, and the lease goes on.
            let now = self.store.now();
            if now >= deadline {
                break;
            }
            self.renew_holding(ticket, lock)?;
            let left = Duration::from_millis((deadline.0 - now.0).max(0) as u64);
            let wait = BACKOFF.get(tries).copied().unwrap_or(EVERY).min(left);
            self.wait_holding(ticket, lock, wait)?;
            // No read starts at or after the bound.
            if self.store.now() >= deadline {
                break;
            }
            tries += 1;
        }
        let mut report = ParkReport {
            step: Step::Merge,
            reason: ParkReason::JobFailed,
            seen: MERGE_UNKNOWN.to_string(),
            logs: Vec::new(),
        };
        let (name, payload) = self.parked_row(&mut report)?;
        // The lock stays until the park is recorded: a failed write is tried
        // again, the lease renewed between tries, before giving up.
        let mut attempts = 0;
        loop {
            match self
                .store
                .append_held(self.held(ticket.id), &name, &payload)
            {
                Ok(_) => return Err(Halt::Parked(report)),
                Err(error) if attempts < PARK_TRIES => {
                    eprintln!(
                        "yardd: recording {}'s unknown-merge park: {error}",
                        ticket.id
                    );
                    attempts += 1;
                    // A failed renewal here does not end the retries.
                    if let Err(Halt::Error(error)) = self.wait_holding(ticket, lock, BACKOFF[0]) {
                        eprintln!("yardd: renewing during the park retries: {error}");
                    }
                }
                Err(error) => {
                    // Outcome unknown and unrecorded: the lock is not
                    // released; its lease ends it.
                    lock.keep_to_lease();
                    return Err(error.into());
                }
            }
        }
    }

    /// Renew the merge lock and the ticket's claim now.
    fn renew_holding(&self, ticket: &Ticket, lock: &MergeLock<'_>) -> Result<(), Halt> {
        let lease = self.settings().lease();
        if !lock.renew()? {
            eprintln!(
                "yardd: {}'s merge lock on {} could not be renewed during the read-back",
                ticket.id, ticket.repo
            );
        }
        self.store.renew_claim(ticket.id, &self.holder, lease)?;
        Ok(())
    }

    /// Let `wait` pass with the merge lock and the ticket's claim renewed
    /// at a third of the shorter lease, as the lock's keeper does: the
    /// keeper keeps it on a real clock, and these renewals on any clock.
    fn wait_holding(
        &self,
        ticket: &Ticket,
        lock: &MergeLock<'_>,
        wait: Duration,
    ) -> Result<(), Halt> {
        let lease = self.settings().lease();
        let step = (lock.lease.min(lease) / 3).max(Duration::from_millis(1));
        let mut left = wait;
        while !left.is_zero() {
            let now = step.min(left);
            self.store.sleep(now);
            left -= now;
            if !lock.renew()? {
                eprintln!(
                    "yardd: {}'s merge lock on {} could not be renewed during the read-back",
                    ticket.id, ticket.repo
                );
            }
            self.store.renew_claim(ticket.id, &self.holder, lease)?;
        }
        Ok(())
    }
}
