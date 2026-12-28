//! Yardd's own CI fix round (repos.md, `rerun_failed_checks`; t-847): a
//! check that failed after its rerun, with no rerun, or with a rerun GitHub
//! refused, and whose failure is not main's, goes to one fix job with the
//! failed logs instead of a `ci_failed` park.

use super::*;
use crate::ports::github::log_failed_tests;

/// How far back a failed test on another ticket's head makes the failure
/// shared: six hours, in milliseconds.
pub(super) const SHARED_WINDOW_MS: i64 = 6 * 60 * 60 * 1000;

impl Conductor<'_> {
    /// The rerun step's end when no rerun of the failed checks is to come:
    /// send yardd's one CI fix round, or park `ci_failed` with `seen` as
    /// before it. It parks when the round was sent already since CI last
    /// passed (the round's head failed again), or when no failed check is
    /// an Actions job, so there is no log to send. A test that also failed
    /// within six hours on another ticket's head that shares none of this
    /// branch's commits parks with the shared list. `refused` is GitHub's
    /// reason when it refused the rerun; it goes into `ci_fix.sent`.
    pub(super) fn ci_fix_or_park(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        pr: Option<&PrRead>,
        seen: String,
        refused: Option<String>,
    ) -> Result<(), Halt> {
        let step = next_step(self.shape(ticket), facts);
        let park = |reason, seen| {
            Err(Halt::Park(ParkReport {
                step,
                reason,
                seen,
                logs: Vec::new(),
            }))
        };
        let failed: Vec<&Check> = match pr {
            Some(PrRead::Ready(snapshot)) => snapshot
                .checks
                .iter()
                .filter(|check| check.state == CheckState::Failed)
                .collect(),
            _ => Vec::new(),
        };
        // A suspect is a fact about the failure, park or round alike.
        self.note_cache_suspect(ticket, facts, pr)?;
        let github = self.code_host.for_ticket(ticket.id);
        let pattern = self
            .settings()
            .failed_test_pattern()
            .as_ref()
            .and_then(|patterns| patterns.compile().ok());
        // What GitHub still holds decides which failed check has a log: a
        // job whose log is empty, or that it does not return, has none
        // (D-847-1), whatever the check's run says.
        let commit = need(&facts.pushed, "a pushed commit")?.clone();
        let logs = if failed.iter().any(|check| check.run.is_some()) {
            match github.ended_failed_logs(&ticket.repo, &commit) {
                Ok(logs) => logs,
                // A park holds on no log; a round needs the logs.
                Err(_) if facts.ci_fix_sent => Vec::new(),
                Err(error) => return Err(error.into()),
            }
        } else {
            Vec::new()
        };
        let (with_log, no_log): (Vec<&Check>, Vec<&Check>) = failed.iter().partition(|check| {
            check.run.is_some()
                && logs
                    .iter()
                    .any(|found| found.job == check.name && !found.log.trim().is_empty())
        });
        let mut tests: Vec<String> = Vec::new();
        for FailedLog { job, log, .. } in &logs {
            if !failed.iter().any(|check| &check.name == job) {
                continue;
            }
            for test in log_failed_tests(pattern.as_ref(), log) {
                if !tests.contains(&test) {
                    tests.push(test);
                }
            }
        }
        // What `fix_first_pattern` names, for the round to be told (t-1770).
        let fix_first = ci_repeat::fix_first_names(
            self.fix_first().as_ref(),
            logs.iter()
                .filter(|log| failed.iter().any(|check| check.name == log.job)),
        );
        // A head that parks is evidence for the next ticket's comparison
        // as much as one that is sent a round (t-847).
        let record = || -> Result<(), Halt> {
            if !tests.is_empty() {
                let event = Event::CiFailedSeen {
                    commit: commit.clone(),
                    tests: tests.clone(),
                };
                self.append(ticket.id, &event)?;
            }
            Ok(())
        };
        let park_noting = |seen: String| -> Result<(), Halt> {
            record()?;
            park(ParkReason::CiFailed, seen)
        };
        // Only a failure with no Actions job at all has nothing to send; a
        // job whose log is gone is sent, named as having none (D-847-1).
        let actions = failed.iter().any(|check| check.run.is_some());
        if facts.ci_fix_sent || !actions {
            return park_noting(seen);
        }
        let names = |checks: &[&Check]| -> Vec<String> {
            let mut names: Vec<String> = Vec::new();
            for check in checks {
                if !names.contains(&check.name) {
                    names.push(check.name.clone());
                }
            }
            names
        };
        let (checks, no_log) = (names(&with_log), names(&no_log));
        // With no test name there is nothing to compare (D-847-1). With a
        // match of `fix_first_pattern` the branch needs a change whatever
        // else failed, so nothing parks as shared (t-1770).
        let comparison = match fix_first.is_empty() {
            true => self.shared_failures(ticket, facts, &tests),
            false => Ok(Default::default()),
        };
        let (shared, elsewhere) = match comparison {
            Ok(result) => {
                if facts.ci_history_failures.is_some() {
                    self.append(
                        ticket.id,
                        &Event::CiHistoryRead {
                            commit: commit.clone(),
                            count: 0,
                            run: self.store.latest_pass(ticket.id)?,
                        },
                    )?;
                }
                result
            }
            Err(ConductorError::Port(error @ PortError::Failed { port: "git", .. })) => {
                let run = self.store.latest_pass(ticket.id)?;
                let count = match facts.ci_history_failures.as_ref() {
                    Some((head, count, previous))
                        if head == &commit
                            && self.store.consecutive_passes(ticket.id, *previous, run)? =>
                    {
                        count + 1
                    }
                    _ => 1,
                };
                self.append(
                    ticket.id,
                    &Event::CiHistoryRead {
                        commit: commit.clone(),
                        count,
                        run,
                    },
                )?;
                if count >= 3 {
                    return park_noting(format!("CI failure history read failed: {error}"));
                }
                return Err(Halt::Wait(step, Wait::CiHistoryRead));
            }
            Err(error) => return Err(error.into()),
        };
        if !elsewhere.is_empty() {
            let elsewhere: Vec<String> = elsewhere.iter().map(TicketId::to_string).collect();
            return park_noting(format!(
                "shared failure: {} also on {}",
                shared.join(", "),
                elsewhere.join(", ")
            ));
        }
        // The brakes count this round as any other: the user sees the
        // brake's park, and nothing records the round (D-847-1).
        let all: Vec<&str> = checks.iter().chain(&no_log).map(String::as_str).collect();
        let about = facts.ci_fix_note(&all).unwrap_or_default();
        let shape = self.shape(ticket);
        let mut rounds = shape.starting(facts);
        let limit = shape.pipeline.rounds_limit();
        let past_max = limit.past_max(rounds.round);
        rounds.stop &= facts.fix_owed.is_none() || past_max;
        if rounds.stop {
            record()?;
            let why = match past_max {
                true => limit.past_max_seen(rounds.round),
                false => format!(
                    "round {} would start and no role has acknowledged",
                    rounds.round
                ),
            };
            return Err(Halt::Park(ParkReport {
                step: Step::RerunCi,
                reason: limit.reason,
                seen: format!("{why} {about}"),
                logs: Vec::new(),
            }));
        }
        let stopped = crate::dispatcher::brake_noting(
            self.store,
            ticket.id,
            &mut crate::dispatcher::Medians::new(),
            self.settings().limits().spend_factor,
            Some(&about),
        )?;
        if stopped {
            record()?;
            // The stop is the ticket's park; the pass ends as one that
            // found the ticket stopped, with no error count.
            return Err(Halt::Error(ConductorError::Port(PortError::ClaimLost {
                port: "spend",
                message: format!("the spend brake stopped {} {about}", ticket.id),
            })));
        }
        let mut told = tests;
        for name in fix_first {
            if !told.contains(&name) {
                told.push(name);
            }
        }
        let event = Event::CiFixSent {
            commit,
            checks,
            tests: told,
            no_log,
            refused,
        };
        self.append(ticket.id, &event)?;
        Ok(())
    }

    /// The `tests` that also failed, within [`SHARED_WINDOW_MS`], on the
    /// CI of another ticket's head that shares none of this branch's
    /// commits, as its `wait_ci.rerun`, `ci_fix.sent` or `ci_failed.seen` named them, and the
    /// tickets they failed on. A head shares the branch's commits when it is
    /// in the branch's history, or holds the branch's first pushed commit.
    /// A branch whose own commits are known (every commit of its history
    /// that main lacks) shares when any of them is in the other head's history, so a
    /// branch that diverged after a common first commit is related. A git
    /// read that fails leaves the relationship unknown.
    fn shared_failures(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        tests: &[String],
    ) -> Result<(Vec<String>, Vec<TicketId>), ConductorError> {
        let mut shared: Vec<String> = Vec::new();
        let mut elsewhere: Vec<TicketId> = Vec::new();
        if tests.is_empty() {
            return Ok((shared, elsewhere));
        }
        let since = Timestamp(self.store.now().0 - SHARED_WINDOW_MS);
        let worktree = facts.worktree.as_ref();
        let first = facts.pushed_all.first();
        let head = facts.pushed.as_ref();
        // Read branch history only if a same-repo failure needs comparing.
        let mut mine = None;
        for row in self.store.events_since(since)? {
            if row.ticket == ticket.id {
                continue;
            }
            let (commit, theirs) = match Event::from_row(&row) {
                Ok(Event::RerunRequested { commit, tests, .. })
                | Ok(Event::CiFixSent { commit, tests, .. })
                | Ok(Event::CiFailedSeen { commit, tests }) => (commit, tests),
                _ => continue,
            };
            let both: Vec<&String> = tests.iter().filter(|test| theirs.contains(test)).collect();
            if both.is_empty() || self.store.ticket(row.ticket)?.repo != ticket.repo {
                continue;
            }
            if facts.pushed_all.contains(&commit) {
                continue;
            }
            if mine.is_none() {
                mine = Some(match worktree.zip(head) {
                    Some((worktree, head)) => self.branch_commits(worktree, &ticket.repo, head)?,
                    None => None,
                });
            }
            let related = match worktree {
                Some(worktree) => {
                    facts.pushed_all.contains(&commit)
                        || match mine.as_ref().and_then(Option::as_ref) {
                            Some(mine) => {
                                let mut related = false;
                                for ours in mine {
                                    if ours == &commit
                                        || self.git.is_ancestor(worktree, ours, &commit)?
                                    {
                                        related = true;
                                        break;
                                    }
                                }
                                related
                            }
                            None => {
                                let at_head = match head {
                                    Some(head) => self.git.is_ancestor(worktree, &commit, head)?,
                                    None => false,
                                };
                                at_head
                                    || match first {
                                        Some(first) => {
                                            self.git.is_ancestor(worktree, first, &commit)?
                                        }
                                        None => false,
                                    }
                            }
                        }
                }
                None => facts.pushed_all.contains(&commit),
            };
            if related {
                continue;
            }
            for test in both {
                if !shared.contains(test) {
                    shared.push(test.clone());
                }
            }
            if !elsewhere.contains(&row.ticket) {
                elsewhere.push(row.ticket);
            }
        }
        elsewhere.sort();
        Ok((shared, elsewhere))
    }

    /// Every commit in `head`'s history that main lacks, through every
    /// parent, or `None` when there are over 500. A failed read
    /// is returned as an error rather than treated as the capped fallback.
    fn branch_commits(
        &self,
        worktree: &Worktree,
        repo: &str,
        head: &CommitSha,
    ) -> Result<Option<Vec<CommitSha>>, crate::ports::PortError> {
        let mut found: Vec<CommitSha> = Vec::new();
        let mut open = vec![head.clone()];
        while let Some(at) = open.pop() {
            if found.contains(&at) {
                continue;
            }
            if self.git.commit_on_base(repo, &at.0)? {
                continue;
            }
            if found.len() >= 500 {
                return Ok(None);
            }
            open.extend(self.git.parents(worktree, &at)?);
            found.push(at);
        }
        Ok(Some(found))
    }
}
