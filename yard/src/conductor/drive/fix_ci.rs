//! The `fix_ci` job: a CI failure that stood after `wait_ci`'s rerun goes
//! to a fix at once, with only the new failures, bounded rounds and one
//! more rerun for a suspected flake (ci-throughput.md, section 3).

use super::super::position::CiFailure;
use super::ci_excerpt;
use super::*;
use crate::ports::github::{FailedRuns, RunAttempt};
use crate::ports::job_runner::UNSENT_CHECK_LOG;
use crate::store::earlier_handoffs_section;

/// The brief section a `fix_ci` job is added, in the briefs dir:
/// `{{commit}}`, `{{round}}`, `{{rerun}}`, `{{cause_first}}`, `{{logs}}`
/// and `{{earlier}}`.
pub const FIX_CI_BRIEF: &str = "fix-ci.md";

/// The round from which a `fix_ci` job must show the cause before any
/// change.
const CAUSE_FIRST_ROUND: u32 = 3;

impl Conductor<'_> {
    /// [`Self::fix_step`] for a `fix_ci` node: the job is sent `failure`'s
    /// checks and their logs. A job that ends `blocked` with kind `flake`
    /// has CI rerun once more on the same commit; a pass records
    /// `flake.seen`, a failure starts the next round.
    pub(super) fn fix_ci_step(
        &self,
        at: StepRun<'_>,
        brief: String,
        failure: &CiFailure,
    ) -> Result<(), Halt> {
        let StepRun {
            step,
            ticket,
            run,
            facts,
            ..
        } = at;
        let worktree = need(&facts.worktree, "a worktree")?;
        let commit = failure.commit.clone();
        // A suspected flake whose rerun GitHub did not take yet: ask again,
        // with no new job (its round is counted).
        if facts.flake_owed.as_ref() == Some(&commit) {
            return self.request_rerun(ticket, facts, &commit, failure.checks.clone());
        }
        let round = facts.fix_ci_rounds + 1;
        let (section, ci_log) = self.fix_ci_brief(ticket, at.pr, failure, round)?;
        let brief = format!("{brief}\n\n{section}");
        let mut spec = self.step_spec(at, JobKind::Fix, worktree, brief, Vec::new())?;
        spec.lane.ci_log = ci_log;
        let (job, result) = loop {
            let ran = self.run_job(step, run, &spec, None, true);
            // A job that ended blocked parks for its taker; the round it
            // spent counts all the same, and the failure stands for the next.
            if let Err(Halt::Park(report)) = &ran {
                self.record_blocked_round(ticket.id, report.reason)?;
            }
            let (job, state, result, retried) = ran?;
            if retried {
                continue;
            }
            match (state, &result.output) {
                (JobState::Succeeded, _) => break (job, result),
                (JobState::Failed, JobOutput::Flake { what }) => {
                    return self.flake_rerun(ticket, facts, job, &commit, what.clone());
                }
                _ => return Err(self.job_failed(step, &spec, job, result)?),
            }
        };
        let head = match self.git.changed(worktree)? {
            true => {
                let message = format!("{}: fix CI, round {round}", ticket.id);
                self.commit_job_work(ticket.id, job, worktree, &message)?
            }
            false => self.git.current_head(worktree)?,
        };
        self.save_wip(ticket.id, job)?;
        let event = Event::Fixed {
            job,
            commit: head,
            round,
            report: Some(result.log),
            findings: Vec::new(),
            unclaimed: Vec::new(),
            evidence_notes: Vec::new(),
            claims: Vec::new(),
            node: self.job_node(ticket, facts, Step::Fix, Brief::FixCi),
        };
        Ok(self.append(ticket.id, &event)?)
    }

    /// A `fix_ci` job that ended `blocked` and parked (`environment`,
    /// `denied`, or `main_red` and `other`, which park as a failed job)
    /// is a round: `fix_ci.blocked` names the newest job and its kind. A
    /// park of a job that recorded no `blocked` end records nothing.
    fn record_blocked_round(&self, ticket: TicketId, reason: ParkReason) -> Result<(), Halt> {
        if !matches!(
            reason,
            ParkReason::Environment | ParkReason::Denied | ParkReason::JobFailed
        ) {
            return Ok(());
        }
        let Some(job) = self.store.jobs(ticket)?.into_iter().last() else {
            return Ok(());
        };
        let handoff = self.store.handoff(job.id)?;
        let kind = match (&handoff, reason) {
            (Some(handoff), _) if handoff.outcome == "blocked" => handoff.form["blocked"]["kind"]
                .as_str()
                .unwrap_or("other")
                .to_string(),
            (_, ParkReason::Environment) => "environment".to_string(),
            (_, ParkReason::Denied) => "denied".to_string(),
            _ => return Ok(()),
        };
        let event = Event::FixCiBlocked { job: job.id, kind };
        self.append_all(ticket, &[event])
    }

    /// `events` in one write, held by this conductor.
    fn append_all(&self, ticket: TicketId, events: &[Event]) -> Result<(), Halt> {
        let rows = events
            .iter()
            .map(|event| event.to_record())
            .collect::<Result<Vec<_>, _>>()
            .map_err(StoreError::Json)
            .map_err(ConductorError::from)?;
        self.store
            .append_held_all(self.held(ticket), &rows)
            .map_err(ConductorError::from)?;
        Ok(())
    }

    /// A `fix_ci` job's suspected flake: CI's failed jobs run once more on
    /// `commit`, outside `wait_ci`'s own rerun. The round counts as soon as
    /// the job ends, before GitHub is asked, so a refusal, a wait or a stop
    /// leaves it counted and the rerun owed. A commit already rerun for a
    /// flake is not rerun again: its failure stands and starts the next
    /// round, told the rerun failed.
    fn flake_rerun(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        job: JobId,
        commit: &CommitSha,
        what: String,
    ) -> Result<(), Halt> {
        let suspected = Event::FlakeSuspected {
            job,
            commit: commit.clone(),
            what,
        };
        if facts.flake_rerun.as_ref() == Some(commit) {
            let (checks, new, jobs, build_failed) = facts
                .ci_failure
                .as_ref()
                .map(|failure| {
                    (
                        failure.checks.clone(),
                        failure.new.clone(),
                        failure.jobs.clone(),
                        failure.build_failed.clone(),
                    )
                })
                .unwrap_or_default();
            let again = Event::CiFailed {
                commit: commit.clone(),
                checks,
                rerun_failed: true,
                new,
                jobs,
                build_failed,
                // The first failure on this head recorded its tests.
                tests: Vec::new(),
            };
            return self.append_all(ticket.id, &[suspected, again]);
        }
        self.append_all(ticket.id, &[suspected])?;
        let checks = facts
            .ci_failure
            .as_ref()
            .map(|failure| failure.checks.clone())
            .unwrap_or_default();
        self.request_rerun(ticket, facts, commit, checks)
    }

    /// Ask GitHub to rerun the failed jobs on `commit` for a suspected
    /// flake whose round is recorded, at whatever attempt each failed run
    /// is on (`GitHub::rerun_failed_jobs`; wait_ci's own rerun has used
    /// attempt 2 already). Each run's attempt is recorded before the ask.
    /// Until GitHub takes the request the rerun stays owed (`flake_owed`):
    /// the next pass asks again and starts no fix job.
    fn request_rerun(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        commit: &CommitSha,
        checks: Vec<String>,
    ) -> Result<(), Halt> {
        if facts.flake_asked.as_ref() == Some(commit) {
            return self.replay_rerun(ticket, facts, commit, checks);
        }
        let github = self.code_host.for_ticket(ticket.id);
        let runs = match github.failed_runs(&ticket.repo, commit)? {
            FailedRuns::NotDone => return Err(Halt::Wait(Step::Fix, Wait::FailedRunNotDone)),
            FailedRuns::Done(runs) if runs.is_empty() => {
                return self
                    .append(
                        ticket.id,
                        &Event::FlakeRerunUnavailable {
                            commit: commit.clone(),
                        },
                    )
                    .map_err(Into::into);
            }
            FailedRuns::Done(runs) => runs,
        };
        let asked = Event::FlakeRerunAsked {
            commit: commit.clone(),
            declined: false,
            requested: runs.clone(),
        };
        self.append_all(ticket.id, &[asked])?;
        // An error says nothing of whether the request was taken: it stays
        // asked.
        self.ask_runs(ticket, commit, checks, &runs)
    }

    /// Ask for each of `runs` on its own, so GitHub's answer to one never
    /// hides another's. Every run is asked. All taken: recorded and waited
    /// on. None taken: the ask is declined, as `rerun_answered` does. Some
    /// taken and some not: the ask stays recorded, so the next pass reads
    /// the taken runs back and asks the others again, and the first
    /// refusal parks (or the first not-yet waits) (t-994).
    fn ask_runs(
        &self,
        ticket: &Ticket,
        commit: &CommitSha,
        checks: Vec<String>,
        runs: &[RunAttempt],
    ) -> Result<(), Halt> {
        let github = self.code_host.for_ticket(ticket.id);
        if let Some(cache) = github.main_run_cache() {
            cache.forget(&ticket.repo, &commit.0);
        }
        let mut taken = Vec::new();
        let mut named: Vec<String> = Vec::new();
        let mut stop: Option<Rerun> = None;
        for run in runs {
            let answer = github.rerun_failed_jobs(&ticket.repo, commit, std::slice::from_ref(run));
            if let Some(cache) = github.main_run_cache() {
                cache.forget(&ticket.repo, &commit.0);
            }
            match answer? {
                Rerun::Requested { runs, tests } => {
                    taken.extend(runs);
                    for test in tests {
                        if !named.contains(&test) {
                            named.push(test);
                        }
                    }
                }
                other => {
                    stop.get_or_insert(other);
                }
            }
        }
        match stop {
            None => {
                let answer = Rerun::Requested {
                    runs: taken,
                    tests: named,
                };
                self.rerun_answered(ticket, commit, checks, Reruns::default(), answer)
            }
            Some(answer) if taken.is_empty() => {
                self.rerun_answered(ticket, commit, checks, Reruns::default(), answer)
            }
            Some(Rerun::Refused(reason)) => Err(rerun_refused(commit, &reason)),
            Some(_) => Err(Halt::Wait(Step::Fix, Wait::FailedRunNotDone)),
        }
    }

    /// A flake rerun asked before and never answered in the record: GitHub
    /// raises a run's attempt as soon as it takes a rerun, so a run past
    /// the attempt the ask recorded took it, and is waited on; a run still
    /// on it did not, and is asked again. An ask recorded with no runs
    /// (before t-994) has no baseline to tell a landed request from
    /// wait_ci's own rerun, so it parks, the park letting the next pass ask
    /// afresh (t-971).
    fn replay_rerun(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        commit: &CommitSha,
        checks: Vec<String>,
    ) -> Result<(), Halt> {
        let asked = &facts.flake_asked_runs;
        if asked.is_empty() {
            let lifted = Event::FlakeRerunAsked {
                commit: commit.clone(),
                declined: true,
                requested: Vec::new(),
            };
            self.append_all(ticket.id, &[lifted])?;
            return Err(Halt::Park(ParkReport {
                step: Step::Fix,
                reason: ParkReason::CiFailed,
                seen: format!(
                    "the flake rerun asked of GitHub on {commit} was never recorded and no \
                     rerun is to be seen; a ruling asks again"
                ),
                logs: Vec::new(),
            }));
        }
        // One ask names every run: a run past its recorded attempt took
        // the request and is read back at its attempt with no POST, a run
        // still on it is sent again. The tests named are the asked runs'.
        self.ask_runs(ticket, commit, checks, asked)
    }

    /// Record GitHub's `answer` to a flake rerun, with the runs `landed`
    /// already took: taken, `wait_ci.rerun` and a wait on CI; otherwise the
    /// ask is declined, and a run not done waits, a refusal parks.
    fn rerun_answered(
        &self,
        ticket: &Ticket,
        commit: &CommitSha,
        checks: Vec<String>,
        landed: Reruns,
        answer: Rerun,
    ) -> Result<(), Halt> {
        if !matches!(answer, Rerun::Requested { .. }) {
            let declined = Event::FlakeRerunAsked {
                commit: commit.clone(),
                declined: true,
                requested: Vec::new(),
            };
            self.append_all(ticket.id, &[declined])?;
        }
        match answer {
            Rerun::Requested { runs, tests } => {
                let Reruns {
                    runs: mut all,
                    tests: mut named,
                } = landed;
                all.extend(runs);
                for test in tests {
                    if !named.contains(&test) {
                        named.push(test);
                    }
                }
                let event = Event::RerunRequested {
                    commit: commit.clone(),
                    tests: named,
                    checks,
                    runs: all,
                };
                self.append_all(ticket.id, &[event])?;
                Err(Halt::Wait(Step::WaitCi, Wait::Rerun))
            }
            Rerun::NotYet => Err(Halt::Wait(Step::Fix, Wait::FailedRunNotDone)),
            Rerun::Refused(reason) => Err(rerun_refused(commit, &reason)),
        }
    }

    /// The `fix_ci` section of round `round`'s brief, and the file of whole
    /// logs it names: the failed checks' log excerpts, whether the flake rerun failed, the earlier rounds' handoffs
    /// from round 2, and from round 3 the rule to show the cause first.
    fn fix_ci_brief(
        &self,
        ticket: &Ticket,
        pr: Option<&PrRead>,
        failure: &CiFailure,
        round: u32,
    ) -> Result<(String, Option<String>), Halt> {
        let github = self.code_host.for_ticket(ticket.id);
        let checks: Vec<&Check> = match pr {
            Some(PrRead::Ready(snapshot)) if snapshot.head == failure.commit => snapshot
                .checks
                .iter()
                .filter(|check| {
                    check.state == CheckState::Failed && failure.checks.contains(&check.name)
                })
                .collect(),
            _ => Vec::new(),
        };
        let runs: Vec<_> = checks.iter().filter_map(|check| check.run).collect();
        // Read run completion first, so a run that just ended has its jobs
        // included in the subsequent log read.
        let ended = if runs.is_empty() {
            Vec::new()
        } else {
            github.ended_runs(&ticket.repo, &failure.commit, &runs)?
        };
        let all_logs = github.failed_logs(&ticket.repo, &failure.commit)?;
        let logs = if self.settings().ci_verdict().is_some()
            && failure
                .checks
                .iter()
                .any(|check| check == crate::conductor::verdict::CI_CONTEXT)
        {
            // A synthetic yard/ci failure has no job of its own. The verdict
            // names the new failures by workflow/job even while PR checks
            // still show those jobs as pending; send only those jobs' logs.
            verdict_failure_logs(all_logs, &failure.new)
        } else {
            fix_ci_logs(all_logs, &failure.checks)
        };
        let unread = checks.iter().any(|check| {
            check.run.is_some_and(|run| {
                !ended.contains(&run)
                    && !logs.iter().any(|log| {
                        (log.run == 0 || log.run == run.run)
                            && (check.name == log.job
                                || check.name.ends_with(&format!(" / {}", log.job)))
                            && !log.log.trim().is_empty()
                    })
            })
        });
        if unread
            || logs
                .iter()
                .any(|log| log.run_unfinished && log.log.trim().is_empty())
        {
            return Err(Halt::Wait(Step::Fix, Wait::FailedRunNotDone));
        }
        let rerun = match failure.rerun_failed {
            true => {
                "\nAn earlier round suspected a flake and CI was rerun on this commit: the \
                 rerun failed too, so this is no flake. Find the cause.\n"
            }
            false => "",
        };
        let cause_first = match round >= CAUSE_FIRST_ROUND {
            true => format!(
                "\nThis is round {round}: earlier rounds did not make CI pass. Before any \
                 change, show the cause: a local run of the failing test that fails the same \
                 way as CI, and the line that makes it fail, both in `approach`. A change \
                 without them is not this job's.\n"
            ),
            false => String::new(),
        };
        let earlier = match round >= 2 {
            true => {
                let handoffs = self.fix_ci_handoffs(ticket.id)?;
                let section = earlier_handoffs_section(
                    &handoffs,
                    "earlier fix_ci rounds on this ticket: what they tried, rejected and \
                     were misled by",
                );
                match section.is_empty() {
                    true => String::new(),
                    false => format!("\n{section}"),
                }
            }
            false => String::new(),
        };
        let mut log_text = String::new();
        if !failure.new.is_empty() {
            log_text.push_str(&format!(
                "### The new failures\n\nThese tests fail here and not on main; they are yours, \
                 each by full identity:\n\n{}\n\nAny other failing test in the logs below fails \
                 on main too and is not this job's: leave it.\n\n",
                failure
                    .new
                    .iter()
                    .map(|test| format!("- `{test}`"))
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }
        if !failure.new.is_empty() {
            let mut reports = Vec::new();
            if let Some(gate) = self.settings().ci_verdict()
                && let Ok(runs) = github.commit_runs(&ticket.repo, &failure.commit.0)
            {
                for run in runs {
                    for job in &gate.test_jobs {
                        let prefix = format!("{}/{}: ", run.workflow, job.job);
                        if !failure.new.iter().any(|name| name.starts_with(&prefix)) {
                            continue;
                        }
                        if let Ok(Some(files)) =
                            github.run_artifact(&ticket.repo, run.run, &job.artifact)
                            && let Some(xml) = files.get(crate::conductor::verdict::JUNIT_FILE)
                            && let Ok(report) = crate::conductor::verdict::parse_junit(xml)
                        {
                            reports.push((run.workflow.clone(), job.job.clone(), report));
                        }
                    }
                }
            }
            log_text.push_str(&failure_messages(&failure.new, &reports));
        }
        // Named above the logs: a line can be above the tail sent (t-1770).
        let fix_first = ci_repeat::fix_first_names(self.fix_first().as_ref(), &logs);
        if !fix_first.is_empty() {
            log_text.push_str(&format!(
                "### What only a change clears\n\nCI's logs name these. Neither a rerun nor a \
                 merge of main clears them, so neither was tried:\n\n{}\n\n",
                fix_first
                    .iter()
                    .map(|name| format!("- `{name}`"))
                    .collect::<Vec<_>>()
                    .join("\n")
            ));
        }
        log_text.push_str(&format!(
            "### The failed checks\n\n{}\n",
            failure
                .checks
                .iter()
                .map(|check| format!("- `{check}`"))
                .collect::<Vec<_>>()
                .join("\n")
        ));
        if logs.is_empty() {
            log_text.push_str("\nGitHub gave no log for these checks.\n");
        }
        let (file, too_large) = ci_excerpt::file(&logs);
        if !file.is_empty() {
            // The runner puts the path of the file it writes in place of
            // this sentence.
            log_text.push_str(&format!(
                "\nEach part below is cut from its job's log. The whole logs are in one file, \
                 a `===== <job> =====` line before each: open it for what a part leaves out, \
                 a range at a time. {UNSENT_CHECK_LOG}\n"
            ));
        }
        for job in too_large {
            log_text.push_str(&format!(
                "\nThe whole log of `{job}` is too large to send and is missing.\n"
            ));
        }
        let mut no_room = 0;
        for (FailedLog { job, .. }, excerpt) in logs.iter().zip(ci_excerpt::excerpts(&logs)) {
            let Some(excerpt) = excerpt else {
                no_room += 1;
                continue;
            };
            let output = match excerpt.trim().is_empty() {
                true => "(GitHub no longer has this log)",
                false => excerpt.as_str(),
            };
            log_text.push_str(&format!("\n### {job}\n\n```text\n{output}\n```\n"));
        }
        if no_room > 0 {
            log_text.push_str(&format!(
                "\nNo part of {no_room} more jobs' logs fits here: read them in the file.\n"
            ));
        }
        let round = round.to_string();
        let commit = failure.commit.to_string();
        let rerun = rerun.to_string();
        let text = self
            .settings()
            .briefs()
            .fill(
                FIX_CI_BRIEF,
                &[
                    ("commit", &commit),
                    ("round", &round),
                    ("rerun", &rerun),
                    ("cause_first", &cause_first),
                    ("logs", &log_text),
                    ("earlier", &earlier),
                ],
            )
            .map_err(|message| PortError::Failed {
                port: "briefs",
                message,
            })?;
        let file = (!file.is_empty()).then_some(file);
        Ok((text.trim_end().to_string(), file))
    }

    /// The handoffs of this ticket's earlier `fix_ci` rounds, oldest first:
    /// each `fix.done` its node names `fix_ci`, each suspected flake and
    /// each blocked job.
    fn fix_ci_handoffs(&self, ticket: TicketId) -> Result<Vec<crate::store::Handoff>, Halt> {
        let mut handoffs = Vec::new();
        for event in self.events(ticket)? {
            let job = match event {
                Event::Fixed {
                    job,
                    node: Some(node),
                    ..
                } if node == FIX_CI_NODE => job,
                Event::FlakeSuspected { job, .. } | Event::FixCiBlocked { job, .. } => job,
                _ => continue,
            };
            if let Some(handoff) = self.store.handoff(job)? {
                handoffs.push(handoff);
            }
        }
        Ok(handoffs)
    }
}

/// The park of a flake rerun on `commit` GitHub refused for `reason`.
fn rerun_refused(commit: &CommitSha, reason: &str) -> Halt {
    Halt::Park(ParkReport {
        step: Step::Fix,
        reason: ParkReason::CiFailed,
        seen: format!("the fix_ci job suspects a flake on {commit}; {RERUN_REFUSED}: {reason}"),
        logs: Vec::new(),
    })
}

/// The logs of `checks` among `logs`: a log whose job a check names, whole
/// or as the last part of a `workflow / job` name (never a prefix or other
/// substring, so `test` is not `test-linux`). When
/// none matches (GitHub names a check's job differently), none: a log of
/// another failure is not this job's.
fn fix_ci_logs(logs: Vec<FailedLog>, checks: &[String]) -> Vec<FailedLog> {
    // A log carries only its job's name, not its workflow's: where two logs
    // share a name, a `workflow / job` check cannot tell which is its own,
    // so neither is sent (one may be main's failure).
    let shared = |log: &FailedLog| logs.iter().filter(|other| other.job == log.job).count() > 1;
    let named = |log: &FailedLog| {
        checks.iter().any(|check| {
            check == &log.job || (check.ends_with(&format!(" / {}", log.job)) && !shared(log))
        })
    };
    match logs.iter().any(named) {
        true => logs.iter().filter(|log| named(log)).cloned().collect(),
        false => Vec::new(),
    }
}

/// The report is bounded per test, not by the job log's tail: the panic and
/// first differing line are normally at the start of captured output.
const CI_FAILURE_CHARS: usize = 8000;
/// The characters all the tests' messages share, and the least of each.
const CI_FAILURES_CHARS: usize = 40_000;
const CI_FAILURE_LEAST: usize = 600;

fn failure_messages(
    new: &[String],
    reports: &[(String, String, crate::conductor::verdict::Report)],
) -> String {
    let mut text = String::new();
    let named = new.iter().filter(|name| name.contains(": "));
    let share = (CI_FAILURES_CHARS / named.clone().count().max(1))
        .clamp(CI_FAILURE_LEAST, CI_FAILURE_CHARS);
    for name in named {
        let identity_name = name
            .strip_suffix(crate::conductor::verdict::FIXES_MAIN_TARGET)
            .unwrap_or(name);
        let output = reports.iter().find_map(|(workflow, job, report)| {
            report.output.iter().find_map(|((binary, test), output)| {
                let identity = format!("{workflow}/{job}: {binary} {test}");
                (identity == identity_name && !output.is_empty()).then_some(output)
            })
        });
        text.push_str(&format!("### JUnit failure: {name}\n\n"));
        match output {
            Some(output) => {
                let cut: String = output.chars().take(share).collect();
                text.push_str(&format!("First {share} characters of the failure message and captured output:\n\n```text\n{cut}\n```\n\n"));
            }
            None => text.push_str("The JUnit failure message is missing.\n\n"),
        }
    }
    text
}

/// The jobs a synthetic verdict names as new, by full workflow/job
/// identity. A job-name prefix or a failure forgiven on main matches none.
fn verdict_failure_logs(logs: Vec<FailedLog>, new: &[String]) -> Vec<FailedLog> {
    logs.into_iter()
        .filter(|log| {
            let identity = format!("{}/{}", log.workflow, log.job);
            new.iter().any(|failure| {
                failure.strip_prefix(&identity).is_some_and(|rest| {
                    rest.starts_with(": ")
                        || rest.starts_with(" ended ")
                        || rest.starts_with(" uploaded no ")
                        || rest.starts_with(" failed with ")
                })
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log(job: &str) -> FailedLog {
        FailedLog {
            run_unfinished: false,
            run: 0,
            workflow: String::new(),
            job: job.to_string(),
            log: format!("{job} failed"),
        }
    }

    #[test]
    fn report_handoff_includes_golden_screen_failure_or_says_it_is_missing() {
        let xml = r#"<testsuites><testsuite name="app"><testcase name="screen::golden"><failure message="assertion failed">thread panicked &amp; failed</failure><system-err><![CDATA[first differing line: expected blue, got red]]></system-err></testcase></testsuite></testsuites>"#;
        let report = crate::conductor::verdict::parse_junit(xml).unwrap();
        for name in [
            "app/test: app screen::golden",
            "app/test: app screen::golden (fixes_main target)",
        ] {
            let names = vec![name.to_string()];
            let text = failure_messages(&names, &[("app".into(), "test".into(), report.clone())]);
            assert!(text.contains(name));
            assert!(text.contains("assertion failed"));
            assert!(text.contains("thread panicked & failed"));
            assert!(text.contains("first differing line: expected blue, got red"));
            assert!(!text.contains("message is missing"));
            let missing = failure_messages(&names, &[]);
            assert!(missing.contains("JUnit failure message is missing"));
            let missing =
                failure_messages(&names, &[("other".into(), "test".into(), report.clone())]);
            assert!(missing.contains("JUnit failure message is missing"));
        }
        for tag in ["flakyFailure", "flakyError"] {
            let xml = format!(
                r#"<testsuites><testsuite name="app"><testcase name="screen::golden"><{tag} message="assertion failed">panic before<system-out/>still before<system-err><![CDATA[first differing drawing line]]></system-err>panic after</{tag}></testcase></testsuite></testsuites>"#
            );
            let report = crate::conductor::verdict::parse_junit(&xml).unwrap();
            let names = vec!["app/test: app screen::golden".to_string()];
            let text = failure_messages(&names, &[("app".into(), "test".into(), report)]);
            for expected in [
                "assertion failed",
                "panic before",
                "still before",
                "first differing drawing line",
                "panic after",
            ] {
                assert!(text.contains(expected), "{text}");
            }
            assert!(!text.contains("message is missing"), "{text}");
        }
    }

    #[test]
    fn a_synthetic_verdict_gets_only_its_new_jobs_logs() {
        let in_workflow = |workflow: &str, job: &str| FailedLog {
            workflow: workflow.to_string(),
            ..log(job)
        };
        let logs = vec![
            in_workflow("CI", "mutants"),
            in_workflow("other", "mutants"),
            in_workflow("CI", "mutants-extra"),
            in_workflow("CI", "tests"),
        ];
        let selected = verdict_failure_logs(logs, &["CI/mutants ended failure".to_string()]);
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].workflow, "CI");
        assert_eq!(selected[0].job, "mutants");
    }

    /// The job is sent only the logs of the checks it fixes; when GitHub
    /// names none of them, none.
    #[test]
    fn a_fix_ci_job_gets_the_logs_of_its_checks_only() {
        let jobs = |logs: Vec<FailedLog>| logs.into_iter().map(|l| l.job).collect::<Vec<_>>();
        let checks = vec!["test".to_string()];
        assert_eq!(
            jobs(fix_ci_logs(vec![log("test"), log("lint")], &checks)),
            ["test"]
        );
        assert_eq!(
            jobs(fix_ci_logs(vec![log("build"), log("lint")], &checks)),
            Vec::<String>::new()
        );
        // A job whose name is only part of a failed check's name is not its log.
        assert_eq!(
            jobs(fix_ci_logs(
                vec![log("test"), log("test-linux")],
                &["test-linux".to_string()]
            )),
            ["test-linux"]
        );
        assert_eq!(
            jobs(fix_ci_logs(
                vec![log("test"), log("lint")],
                &["ci / test".to_string()]
            )),
            ["test"]
        );
        // Two workflows' `test` jobs failed: which is the new failure's
        // cannot be told from the name, so neither log is sent.
        assert_eq!(
            jobs(fix_ci_logs(
                vec![log("test"), log("test"), log("lint")],
                &["PR / test".to_string()]
            )),
            Vec::<String>::new()
        );
    }
}
