//! The `yard/ci` verdict on a PR's head, for a repo that sets `ci_verdict`
//! (`docs/design/ci-throughput.md`, section 1): read from the head's runs,
//! judged against main's failing tests now, laid over the PR read, and posted
//! once the pass holds the claim.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::*;
use crate::conductor::verdict::{self as ci, CI_CONTEXT, Failures, RunRead, TestId};
use crate::config::{CiVerdict, CiVerdictGate};
use crate::ports::github::{CommitRun, ForTicket, RunAttempt};
use crate::store::VERDICT_POSTED;

/// How far back main's commits are read for its newest decided head.
const MAIN_DEPTH: usize = 30;

/// What `verdict.posted` records: the status, and what it was decided from,
/// so a later pass on the same head and runs reads no artifact again.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Posted {
    pub head: String,
    pub state: String,
    pub description: String,
    /// Each forgiven test by its full identity.
    pub forgiven: Vec<String>,
    /// Each failure not forgiven.
    pub new: Vec<String>,
    /// main's decided head whose list was read, when one was.
    pub main_commit: Option<String>,
    /// The runs on the head, each `[run, attempt]`.
    pub runs: Vec<(i64, u32)>,
    pub failures: Failures,
    /// main's failing tests at `main_commit`.
    pub main_failing: Vec<TestId>,
}

/// A verdict to post once the claim is held: `None` when the last one on the
/// head says the same.
pub(super) type ToPost = Option<Posted>;

impl Conductor<'_> {
    /// Lay the verdict over `pr` for a repo that sets `ci_verdict`: an open,
    /// mergeable PR's checks read as the verdict says, with `yard/ci` among
    /// them. Every other read passes through. Each read decides again, against
    /// main's list now, so the merge step judges the verdict at the merge.
    pub(super) fn with_verdict(
        &self,
        ticket: &Ticket,
        pr: Option<PrRead>,
    ) -> Result<(Option<PrRead>, ToPost), ConductorError> {
        let Some(gate) = self.config().ci_verdict.clone() else {
            return Ok((pr, None));
        };
        let Some(PrRead::Ready(mut snapshot)) = pr else {
            return Ok((pr, None));
        };
        if snapshot.state != PrState::Open || snapshot.conflicting() {
            return Ok((Some(PrRead::Ready(snapshot)), None));
        }
        // The status GitHub shows is yardd's own, perhaps of an older read.
        snapshot.checks.retain(|check| check.name != CI_CONTEXT);
        let last = self.last_verdict(ticket.id, &snapshot.head)?;
        let (decided, running) = self.decide(ticket, &gate, &snapshot.head, last.as_ref())?;
        lay_over(&mut snapshot, &decided, running);
        let to_post = match &last {
            Some(last)
                if last.state == decided.state
                    && last.description == decided.description
                    && last.runs == decided.runs =>
            {
                None
            }
            _ => Some(decided),
        };
        Ok((Some(PrRead::Ready(snapshot)), to_post))
    }

    /// Post `posted` as `yard/ci` on its head and record it, under the claim.
    pub(super) fn post_verdict(
        &self,
        ticket: &Ticket,
        posted: &Posted,
    ) -> Result<(), ConductorError> {
        self.github.for_ticket(ticket.id).post_ci_status(
            &ticket.repo,
            &CommitSha(posted.head.clone()),
            &posted.state,
            &posted.description,
        )?;
        let payload = serde_json::to_value(posted).map_err(StoreError::Json)?;
        self.store
            .append_held(self.held(ticket.id), VERDICT_POSTED, &payload)?;
        Ok(())
    }

    /// The last verdict recorded on `head`.
    fn last_verdict(
        &self,
        ticket: TicketId,
        head: &CommitSha,
    ) -> Result<Option<Posted>, ConductorError> {
        let events = self.store.events(ticket)?;
        Ok(events
            .iter()
            .rev()
            .filter(|event| event.name == VERDICT_POSTED)
            .filter_map(|event| serde_json::from_value::<Posted>(event.payload.clone()).ok())
            .find(|posted| posted.head == head.0))
    }

    /// The verdict on `head`, and whether a run on it is still going. A read
    /// that fails is no verdict, naming why: the verdict fails closed.
    fn decide(
        &self,
        ticket: &Ticket,
        gate: &CiVerdictGate,
        head: &CommitSha,
        last: Option<&Posted>,
    ) -> Result<(Posted, bool), ConductorError> {
        let github = self.github.for_ticket(ticket.id);
        let mut posted = Posted {
            head: head.0.clone(),
            ..Posted::default()
        };
        let pending = |mut posted: Posted, why: String, running: bool| {
            let verdict = ci::Verdict::Pending(why);
            posted.state = verdict.state().to_string();
            posted.description = verdict.description(None);
            (posted, running)
        };
        let runs = match github.commit_runs(&ticket.repo, &head.0) {
            Ok(runs) => runs,
            Err(error) => {
                return Ok(pending(posted, format!("the head's runs: {error}"), false));
            }
        };
        posted.runs = runs
            .iter()
            .map(|run| (run.run.run, run.run.attempt))
            .collect();
        posted.runs.sort();
        if runs.is_empty() || runs.iter().any(|run| run.status != "completed") {
            return Ok(pending(posted, "CI is running".to_string(), true));
        }
        let reused = last.filter(|last| last.runs == posted.runs && last.state != "pending");
        let failures = match reused {
            Some(last) => last.failures.clone(),
            None => {
                let read = read_runs(&github, &ticket.repo, &runs, gate)
                    .and_then(|reads| ci::read_failures(&reads, &gate.test_jobs));
                match read {
                    Ok(failures) => failures,
                    Err(why) => return Ok(pending(posted, why, false)),
                }
            }
        };
        let failed = !failures.tests.is_empty()
            || (self.config().flake == FlakePolicy::Fail && !failures.flaky.is_empty());
        let mut main = BTreeSet::new();
        if failed && gate.mode == CiVerdict::KnownFailing {
            match self.main_list(ticket, gate, last) {
                Ok((commit, list)) => {
                    posted.main_commit = Some(commit);
                    main = list;
                }
                Err(why) => {
                    posted.failures = failures;
                    return Ok(pending(
                        posted,
                        format!("main's failing tests: {why}"),
                        false,
                    ));
                }
            }
        }
        let targets = match ticket.fixes_main {
            true => self
                .store
                .main_fixes(&ticket.repo)?
                .into_iter()
                .find(|fix| fix.ticket == ticket.id)
                .map(|fix| fix.tests)
                .unwrap_or_default(),
            false => Vec::new(),
        };
        let verdict = ci::judge(&failures, &main, &targets, gate.mode, self.config().flake);
        posted.state = verdict.state().to_string();
        posted.description = verdict.description(posted.main_commit.as_deref());
        let (new, forgiven) = match &verdict {
            ci::Verdict::Pending(_) => (Vec::new(), Vec::new()),
            ci::Verdict::Success { forgiven } => (Vec::new(), forgiven.clone()),
            ci::Verdict::Failure { new, forgiven } => (new.clone(), forgiven.clone()),
        };
        posted.new = new;
        posted.forgiven = forgiven.iter().map(ToString::to_string).collect();
        posted.failures = failures;
        posted.main_failing = main.into_iter().collect();
        Ok((posted, false))
    }

    /// main's failing tests now: its newest decided head among the newest
    /// commits, the head whose push runs all finished (order.md section 4).
    /// The last verdict's list stands while main's decided head is the same.
    fn main_list(
        &self,
        ticket: &Ticket,
        gate: &CiVerdictGate,
        last: Option<&Posted>,
    ) -> Result<(String, BTreeSet<TestId>), String> {
        let github = self.github.for_ticket(ticket.id);
        let commits = github
            .base_commits(&ticket.repo, MAIN_DEPTH)
            .map_err(|error| format!("main's commits: {error}"))?;
        for (index, commit) in commits.iter().enumerate() {
            let runs: Vec<CommitRun> = github
                .commit_runs(&ticket.repo, &commit.0)
                .map_err(|error| format!("main's runs at {commit}: {error}"))?
                .into_iter()
                .filter(|run| run.event == "push")
                .collect();
            let decided = !runs.is_empty()
                && runs.iter().all(|run| {
                    run.status == "completed" && run.conclusion.as_deref() != Some("cancelled")
                });
            if !decided {
                continue;
            }
            if let Some(last) = last
                && last.main_commit.as_deref() == Some(commit.0.as_str())
            {
                return Ok((
                    commit.0.clone(),
                    last.main_failing.iter().cloned().collect(),
                ));
            }
            let reads = read_runs(&github, &ticket.repo, &runs, gate)?;
            let failing = ci::main_failing(&reads, &gate.test_jobs)?;
            if let Err(error) = self.note_masked(&ticket.repo, &commits[index..], &failing) {
                eprintln!("yardd: checking {}'s masked failures: {error}", ticket.repo);
            }
            return Ok((commit.0.clone(), failing));
        }
        Err(format!(
            "no decided head among main's newest {MAIN_DEPTH} commits"
        ))
    }

    /// Section 7, measure 4: a test a merged PR's verdict forgave that still
    /// fails on main at a commit after a merged fix of main's break that
    /// named it. `history` is main from the decided head back.
    fn note_masked(
        &self,
        repo: &str,
        history: &[CommitSha],
        failing: &BTreeSet<TestId>,
    ) -> Result<(), StoreError> {
        if failing.is_empty() {
            return Ok(());
        }
        let merged = self.store.merge_commits(repo)?;
        let fixes: Vec<_> = self
            .store
            .main_fixes(repo)?
            .into_iter()
            .filter_map(|fix| {
                let commit = merged.get(&fix.ticket)?;
                history.iter().any(|seen| &seen.0 == commit).then_some(fix)
            })
            .collect();
        if fixes.is_empty() {
            return Ok(());
        }
        for forgave in self.store.verdicts_forgiven(repo)? {
            for name in &forgave.tests {
                if forgave.masked.contains(name) {
                    continue;
                }
                let Some(test) = failing.iter().find(|test| &test.to_string() == name) else {
                    continue;
                };
                let Some(fix) = fixes.iter().find(|fix| {
                    fix.ticket != forgave.ticket && ci::is_target(&fix.tests, &test.test)
                }) else {
                    continue;
                };
                let why = format!("{}, its fix, merged", fix.ticket);
                self.store
                    .record_masked(forgave.ticket, forgave.pr, name, &why)?;
            }
        }
        Ok(())
    }
}

/// Each run's jobs, with the artifact of every test job that ran.
fn read_runs(
    github: &ForTicket<'_>,
    repo: &str,
    runs: &[CommitRun],
    gate: &CiVerdictGate,
) -> Result<Vec<RunRead>, String> {
    let mut reads = Vec::new();
    for run in runs {
        let attempt = RunAttempt {
            run: run.run.run,
            attempt: run.run.attempt,
        };
        let jobs = github
            .run_jobs(repo, attempt)
            .map_err(|error| format!("{} run {}'s jobs: {error}", run.workflow, run.run.run))?;
        let mut artifacts = std::collections::BTreeMap::new();
        for job in &jobs {
            let Some(test_job) = gate.test_jobs.iter().find(|test| test.job == job.name) else {
                continue;
            };
            if !matches!(job.conclusion.as_deref(), Some("success" | "failure")) {
                continue;
            }
            let files = github
                .run_artifact(repo, run.run.run, &test_job.artifact)
                .map_err(|error| {
                    format!(
                        "{} run {}'s {}: {error}",
                        run.workflow, run.run.run, test_job.artifact
                    )
                })?;
            if let Some(files) = files {
                artifacts.insert(test_job.artifact.clone(), files);
            }
        }
        reads.push(RunRead {
            workflow: run.workflow.clone(),
            status: run.status.clone(),
            conclusion: run.conclusion.clone(),
            jobs,
            artifacts,
        });
    }
    Ok(reads)
}

/// Lay `posted` over the checks: a success passes every failed Actions job; a
/// failure keeps them failed, so a rerun and a merge of main go as they do,
/// and fails `yard/ci` itself when no check failed; no verdict while runs go
/// on holds the failed jobs as pending.
fn lay_over(snapshot: &mut PrSnapshot, posted: &Posted, running: bool) {
    let state = match posted.state.as_str() {
        "success" => CheckState::Passed,
        "failure" => CheckState::Failed,
        _ => CheckState::Pending,
    };
    let actions_failed = |check: &Check| check.state == CheckState::Failed && check.run.is_some();
    match state {
        CheckState::Passed => {
            for check in snapshot.checks.iter_mut().filter(|c| actions_failed(c)) {
                check.state = CheckState::Passed;
                check.conclusion = CheckState::Passed.conclusion();
            }
        }
        CheckState::Pending if running => {
            for check in snapshot.checks.iter_mut().filter(|c| actions_failed(c)) {
                check.state = CheckState::Pending;
                check.conclusion = None;
            }
        }
        _ => {}
    }
    let failed_already = snapshot
        .checks
        .iter()
        .any(|check| check.state == CheckState::Failed);
    if state == CheckState::Failed && failed_already {
        return;
    }
    snapshot.checks.push(Check {
        name: CI_CONTEXT.to_string(),
        state,
        run: None,
        queued: false,
        platform: None,
        conclusion: state.conclusion(),
    });
}
