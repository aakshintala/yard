//! The `yard/ci` verdict on a PR's head, for a repo that sets `ci_verdict`
//! (`docs/design/ci-throughput.md`, section 1): read from the head's runs,
//! judged against main's failing tests now, laid over the PR read, and posted
//! once the pass holds the claim.
//!
//! Holds: `with_verdict` and `post_verdict`: for a repo with `ci_verdict`, the
//! verdict on a PR's head decided on each read, laid over its checks, and
//! posted as `yard/ci` under the claim; `Decider`, which decides a head's
//! verdict for a ticket's PR or one no ticket owns (`hand_verdict.rs`); main's
//! failing tests from its decided head; `verdict.masked` found.
//!
//! Edit it for: Where the verdict's inputs are read and how the conductor reads
//! it.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::*;
use crate::conductor::verdict::{self as ci, CI_CONTEXT, Failures, RunRead, TestId};
use crate::config::{CiVerdict, CiVerdictGate};
use crate::ports::github::{CommitRun, RunAttempt};
use crate::store::VERDICT_POSTED;

/// main's decided head, its runs and the tests failing there.
type MainList = (String, Vec<(i64, u32)>, bool, BTreeSet<TestId>);

/// How far back main's commits are read for its newest decided head.
const MAIN_DEPTH: usize = 30;

/// What `verdict.posted` records: the status, and what it was decided from,
/// so a later pass on the same head and runs reads no artifact again.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Posted {
    pub(crate) head: String,
    pub(crate) state: String,
    pub(crate) description: String,
    /// Each forgiven test by its full identity.
    pub(crate) forgiven: Vec<String>,
    /// Each failure not forgiven.
    pub(crate) new: Vec<String>,
    /// main's decided head whose list was read, when one was.
    pub(crate) main_commit: Option<String>,
    /// The runs on the head, each `[run, attempt]`.
    pub(crate) runs: Vec<(i64, u32)>,
    pub(crate) failures: Failures,
    /// The tests in `failures` (failed and flaky) by the run that failed
    /// them, `[run, attempt, tests]`, a run that failed none left out: which
    /// run's new attempt is a rerun of a test (D-1520-1). Empty in an older
    /// record.
    pub(crate) failed_in: Vec<(i64, u32, Vec<TestId>)>,
    /// main's failing tests at `main_commit`.
    pub(crate) main_failing: Vec<TestId>,
    /// The runs on main's `main_commit`, each `[run, attempt]`: a rerun of
    /// one makes the list read again.
    pub(crate) main_runs: Vec<(i64, u32)>,
    /// Whether main's decided head had a run that did not succeed, whatever
    /// failed in it: red or green for measure 1, which `main_failing`
    /// (tests only) cannot say. `None`: main was not read.
    pub(crate) main_red: Option<bool>,
    /// What each run on the head cost the runners, `[run, attempt,
    /// seconds]`: the sum of its jobs' durations (section 7, measure 2).
    pub(crate) runner_seconds: Vec<(i64, u32, u64)>,
}

/// What a head's verdict is decided with: the store, GitHub as the calls are
/// made (for a ticket, or for none), the repo and its flake policy.
pub(crate) struct Decider<'a> {
    pub(crate) store: &'a Store,
    pub(crate) code_host: &'a dyn GitHub,
    pub(crate) repo: &'a str,
    pub(crate) flake: FlakePolicy,
}

/// Whether the public status and its recorded run and forgiveness inputs
/// are unchanged. Failure details alone do not trigger another status post.
fn same_post(last: &Posted, decided: &Posted) -> bool {
    last.state == decided.state
        && last.description == decided.description
        && last.forgiven == decided.forgiven
        && last.runs == decided.runs
}

/// A verdict to post once the claim is held: `None` when the last one on the
/// head says the same.
pub(super) type ToPost = Option<Posted>;

impl Conductor<'_> {
    /// Whether none of these local test names fails on main's newest decided
    /// head. Missing CI information is not proof, so it keeps the old path.
    pub(super) fn local_tests_clear_on_main(&self, ticket: &Ticket, tests: &[String]) -> bool {
        let github = self.code_host.for_ticket(ticket.id);
        if let Some(gate) = self.settings().ci_verdict() {
            let decider = Decider {
                store: self.store,
                code_host: &github,
                repo: &ticket.repo,
                flake: self.settings().flake(),
            };
            return decider
                .main_list_complete(&gate)
                .is_ok_and(|(_, _, _, failing)| {
                    failing.iter().all(|case| !tests.contains(&case.test))
                });
        }
        let Ok(commits) = github.base_commits(&ticket.repo, MAIN_DEPTH) else {
            return false;
        };
        for (index, commit) in commits.into_iter().enumerate() {
            let Ok(runs) = crate::ports::github::main_run_cache::read(
                &github,
                &ticket.repo,
                &commit.0,
                index > 0,
                &|| self.store.monotonic(),
            ) else {
                return false;
            };
            let runs: Vec<_> = runs.into_iter().filter(|run| run.event == "push").collect();
            if runs.is_empty()
                || runs.iter().any(|run| {
                    run.status != "completed" || run.conclusion.as_deref() == Some("cancelled")
                })
            {
                continue;
            }
            if runs
                .iter()
                .all(|run| matches!(run.conclusion.as_deref(), Some("success" | "skipped")))
            {
                return true;
            }
            // A failed job may have failed without printing a test name. It
            // cannot prove any of the local failures absent from main.
            let Ok(logs) = github.failed_logs(&ticket.repo, &commit) else {
                return false;
            };
            if logs.is_empty() || logs.iter().any(|log| log.log.is_empty()) {
                return false;
            }
            let pattern = self
                .settings()
                .failed_test_pattern()
                .and_then(|p| p.compile().ok());
            return logs.iter().all(|log| {
                let names = crate::ports::github::log_failed_tests(pattern.as_ref(), &log.log);
                !names.is_empty() && names.iter().all(|name| !tests.contains(name))
            });
        }
        false
    }

    /// Lay the verdict over `pr` for a repo that sets `ci_verdict`: an open,
    /// mergeable PR's checks read as the verdict says, with `yard/ci` among
    /// them. Every other read passes through. Each read decides again, against
    /// main's list now, so the merge step judges the verdict at the merge.
    pub(super) fn with_verdict(
        &self,
        ticket: &Ticket,
        pr: Option<PrRead>,
    ) -> Result<(Option<PrRead>, ToPost), ConductorError> {
        let Some(gate) = self.settings().ci_verdict().clone() else {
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
        let github = self.code_host.for_ticket(ticket.id);
        let decider = Decider {
            store: self.store,
            code_host: &github,
            repo: &ticket.repo,
            flake: self.settings().flake(),
        };
        let fixes = ticket.fixes_main.then_some(ticket.id);
        let (decided, running) = decider.decide(fixes, &gate, &snapshot.head, last.as_ref())?;
        lay_over(&mut snapshot, &decided, running);
        let to_post = match &last {
            Some(last) if same_post(last, &decided) => None,
            _ => Some(decided),
        };
        Ok((Some(PrRead::Ready(snapshot)), to_post))
    }

    /// Post `posted` as `yard/ci` on its head and record it, under the claim.
    pub(super) fn post_verdict(
        &self,
        ticket: &Ticket,
        posted: &Posted,
        pr: Option<PrNumber>,
    ) -> Result<(), ConductorError> {
        let had_note = self.forgiven_note(ticket.id)?.is_some();
        self.code_host.for_ticket(ticket.id).post_ci_status(
            &ticket.repo,
            &CommitSha(posted.head.clone()),
            &posted.state,
            &posted.description,
        )?;
        let payload = serde_json::to_value(posted).map_err(StoreError::Json)?;
        self.store
            .append_held(self.held(ticket.id), VERDICT_POSTED, &payload)?;
        // A nextest retry that passed is a flake sighting, whichever the
        // policy: once per test and head.
        let recorded = self.counted(self.store.events_keyed(
            ticket.id,
            &["flake.seen"],
            "commit",
            &posted.head,
        )?)?;
        let flaky: Vec<String> = posted
            .failures
            .flaky
            .iter()
            .filter(|test| !posted.failures.build_failed.contains(test))
            .map(ToString::to_string)
            .filter(|test| {
                !recorded.iter().any(|event| {
                    matches!(event, Event::FlakeSeen { test: seen, commit, source, .. }
                        if seen == test && commit.0 == posted.head && source == "ci")
                })
            })
            .collect();
        if !flaky.is_empty() {
            self.flakes_seen(
                ticket,
                &CommitSha(posted.head.clone()),
                &flaky,
                Seen::Ci,
                None,
            )?;
        }
        // The PR body lists what the verdict forgave: written again when the
        // list is now there or was.
        if let Some(pr) = pr
            && (had_note || !posted.forgiven.is_empty())
        {
            self.write_pr_body(ticket, pr, None)?;
        }
        Ok(())
    }

    /// The PR body's list of what the newest verdict forgave, when it did.
    pub(super) fn forgiven_note(&self, ticket: TicketId) -> Result<Option<String>, StoreError> {
        let newest = newest_posted(|before| {
            let rows = self.store.newest_named(ticket, &[VERDICT_POSTED], before)?;
            Ok(rows.into_iter().next())
        })?;
        Ok(newest
            .filter(|posted| posted.state == "success" && !posted.forgiven.is_empty())
            .map(|posted| {
                let at = posted.main_commit.as_deref().unwrap_or("?");
                let at = &at[..at.len().min(8)];
                let lines: Vec<String> = posted
                    .forgiven
                    .iter()
                    .map(|test| format!("- {test}"))
                    .collect();
                format!(
                    "Tests the `yard/ci` verdict forgave, failing on main at {at}:\n\n{}",
                    lines.join("\n")
                )
            }))
    }

    /// The last verdict recorded on `head`.
    pub(super) fn last_verdict(
        &self,
        ticket: TicketId,
        head: &CommitSha,
    ) -> Result<Option<Posted>, ConductorError> {
        Ok(newest_posted(|before| {
            self.store
                .newest_keyed(ticket, &[VERDICT_POSTED], "head", &head.0, before)
        })?)
    }

    /// Every verdict recorded on `head`, oldest first.
    pub(super) fn verdicts_on(
        &self,
        ticket: TicketId,
        head: &CommitSha,
    ) -> Result<Vec<Posted>, ConductorError> {
        let rows = self
            .store
            .events_keyed(ticket, &[VERDICT_POSTED], "head", &head.0)?;
        Ok(rows
            .into_iter()
            .filter_map(|row| serde_json::from_value(row.payload).ok())
            .collect())
    }
}

/// The newest verdict that reads, of those `newest` gives before a sequence.
fn newest_posted(
    newest: impl Fn(i64) -> Result<Option<EventRow>, StoreError>,
) -> Result<Option<Posted>, StoreError> {
    let mut before = i64::MAX;
    while let Some(row) = newest(before)? {
        if let Ok(posted) = serde_json::from_value(row.payload) {
            return Ok(Some(posted));
        }
        before = row.seq;
    }
    Ok(None)
}

impl Decider<'_> {
    /// The verdict on `head`, and whether a run on it is still going. A read
    /// that fails is no verdict, naming why: the verdict fails closed.
    /// `fixes`: the ticket, marked `fixes_main`, whose PR this is; the tests
    /// its fix targets are not forgiven.
    pub(crate) fn decide(
        &self,
        fixes: Option<TicketId>,
        gate: &CiVerdictGate,
        head: &CommitSha,
        last: Option<&Posted>,
    ) -> Result<(Posted, bool), ConductorError> {
        let github = self.code_host;
        let repo = self.repo;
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
        let runs = match github.commit_runs(repo, &head.0) {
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
            Some(last) => {
                posted.runner_seconds = last.runner_seconds.clone();
                posted.failed_in = last.failed_in.clone();
                last.failures.clone()
            }
            None => {
                let read = read_runs(github, repo, &runs, gate, Some(head)).and_then(|reads| {
                    posted.runner_seconds = reads
                        .iter()
                        .zip(&runs)
                        .map(|(read, run)| {
                            let seconds = read.jobs.iter().map(|job| job.seconds).sum();
                            (run.run.run, run.run.attempt, seconds)
                        })
                        .collect();
                    posted.runner_seconds.sort();
                    let failures = ci::read_failures(&reads, &gate.test_jobs)?;
                    for (read, run) in reads.iter().zip(&runs) {
                        let one = std::slice::from_ref(read);
                        let own = ci::read_failures(one, &gate.test_jobs)?;
                        let tests: Vec<TestId> = own
                            .tests
                            .into_iter()
                            .chain(own.flaky)
                            .filter(|test| !own.build_failed.contains(test))
                            .collect();
                        if !tests.is_empty() {
                            posted.failed_in.push((run.run.run, run.run.attempt, tests));
                        }
                    }
                    Ok(failures)
                });
                match read {
                    Ok(failures) => failures,
                    Err(why) => return Ok(pending(posted, why, false)),
                }
            }
        };
        let tests_failed = !failures.tests.is_empty()
            || (self.flake == FlakePolicy::Fail && !failures.flaky.is_empty());
        let mut main = BTreeSet::new();
        // main's list is read for any failed head: a test failure needs it
        // to be forgiven, and a build or lint failure is measured against it
        // (section 7, measure 1).
        if (tests_failed || !failures.other.is_empty()) && gate.mode == CiVerdict::KnownFailing {
            match self.main_list(gate, last) {
                Ok((commit, runs, red, list)) => {
                    posted.main_red = Some(red);
                    posted.main_commit = Some(commit);
                    posted.main_runs = runs;
                    main = list;
                }
                Err(why) if tests_failed => {
                    posted.failures = failures;
                    return Ok(pending(
                        posted,
                        format!("main's failing tests: {why}"),
                        false,
                    ));
                }
                // Only failures main cannot excuse: the verdict is decided.
                Err(_) => {}
            }
        }
        let targets = match fixes {
            Some(ticket) => self
                .store
                .main_fixes(repo)?
                .into_iter()
                .find(|fix| fix.ticket == ticket)
                .map(|fix| fix.tests)
                .unwrap_or_default(),
            None => Vec::new(),
        };
        let verdict = ci::judge(&failures, &main, &targets, gate.mode, self.flake);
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
    pub(super) fn main_list(
        &self,
        gate: &CiVerdictGate,
        last: Option<&Posted>,
    ) -> Result<MainList, String> {
        self.main_list_inner(gate, last, false)
    }

    /// A local repair needs proof that no test result on main is missing.
    fn main_list_complete(&self, gate: &CiVerdictGate) -> Result<MainList, String> {
        self.main_list_inner(gate, None, true)
    }

    fn main_list_inner(
        &self,
        gate: &CiVerdictGate,
        last: Option<&Posted>,
        require_complete: bool,
    ) -> Result<MainList, String> {
        let (github, repo) = (self.code_host, self.repo);
        let commits = github
            .base_commits(repo, MAIN_DEPTH)
            .map_err(|error| format!("main's commits: {error}"))?;
        for (index, commit) in commits.iter().enumerate() {
            let runs: Vec<CommitRun> = crate::ports::github::main_run_cache::read(
                github,
                repo,
                &commit.0,
                index > 0,
                &|| self.store.monotonic(),
            )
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
            let mut keys: Vec<(i64, u32)> = runs
                .iter()
                .map(|run| (run.run.run, run.run.attempt))
                .collect();
            keys.sort();
            let red = runs
                .iter()
                .any(|run| !matches!(run.conclusion.as_deref(), Some("success" | "skipped")));
            // The list stands while the same runs decided main's head: a
            // rerun on the same commit is a new attempt and reads again.
            if let Some(last) = last
                && last.main_commit.as_deref() == Some(commit.0.as_str())
                && last.main_runs == keys
            {
                return Ok((
                    commit.0.clone(),
                    keys,
                    red,
                    last.main_failing.iter().cloned().collect(),
                ));
            }
            let reads = read_runs(github, repo, &runs, gate, None)?;
            if require_complete {
                let failures = ci::read_failures(&reads, &gate.test_jobs)?;
                let missing_job = gate.test_jobs.iter().any(|test| {
                    !reads.iter().any(|run| {
                        run.jobs.iter().any(|job| {
                            job.name == test.job
                                && matches!(job.conclusion.as_deref(), Some("success" | "failure"))
                        })
                    })
                });
                let unaccounted_run = reads.iter().any(|run| {
                    !matches!(run.conclusion.as_deref(), Some("success" | "skipped"))
                        && ci::read_failures(std::slice::from_ref(run), &gate.test_jobs)
                            .is_ok_and(|failed| failed.tests.is_empty() && failed.other.is_empty())
                });
                if missing_job
                    || unaccounted_run
                    || !failures.other.is_empty()
                    || !failures.build_failed.is_empty()
                {
                    return Err("main has failures without complete test results".to_string());
                }
            }
            let failing = ci::main_failing(&reads, &gate.test_jobs)?;
            if let Err(error) = self.note_masked(repo, &commits[index..], &failing) {
                eprintln!("yardd: checking {repo}'s masked failures: {error}");
            }
            return Ok((commit.0.clone(), keys, red, failing));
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

/// Each run's jobs, with the artifact of every test job that ran and, on
/// `head`, the log of every test job that failed, for a stale quarantine
/// entry (t-1252). A log GitHub cannot give leaves the job's failure as it
/// reads without one: still a failure.
fn read_runs(
    github: &dyn GitHub,
    repo: &str,
    runs: &[CommitRun],
    gate: &CiVerdictGate,
    head: Option<&CommitSha>,
) -> Result<Vec<RunRead>, String> {
    let mut reads = Vec::new();
    let mut logs: Option<Vec<FailedLog>> = None;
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
                .run_artifact(repo, run.run, &test_job.artifact)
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
        let mut job_logs = std::collections::BTreeMap::new();
        if let Some(head) = head {
            for job in &jobs {
                let failed_test_job = job.conclusion.as_deref() == Some("failure")
                    && gate.test_jobs.iter().any(|test| test.job == job.name);
                if !failed_test_job {
                    continue;
                }
                let failed = logs.get_or_insert_with(|| {
                    github.ended_failed_logs(repo, head).unwrap_or_default()
                });
                let log = failed.iter().find(|log| {
                    log.job == job.name
                        && (log.run == 0 || log.run == run.run.run)
                        && (log.workflow.is_empty() || log.workflow == run.workflow)
                });
                if let Some(log) = log {
                    job_logs.insert(job.name.clone(), log.log.clone());
                }
            }
        }
        reads.push(RunRead {
            workflow: run.workflow.clone(),
            status: run.status.clone(),
            conclusion: run.conclusion.clone(),
            jobs,
            artifacts,
            logs: job_logs,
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

#[cfg(test)]
mod posting_tests {
    use super::*;

    #[test]
    fn failure_details_alone_do_not_repost_the_same_verdict() {
        let last = Posted {
            state: "failure".into(),
            description: "same failure".into(),
            runs: vec![(1, 1)],
            ..Posted::default()
        };
        let mut decided = last.clone();
        decided.new.push("another failure".into());
        decided
            .failures
            .other
            .push("yard/check ended failure".into());
        assert!(same_post(&last, &decided));
        decided.description = "changed failure".into();
        assert!(!same_post(&last, &decided));
    }
}
