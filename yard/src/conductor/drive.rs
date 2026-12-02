//! The loop that moves one ticket: derive the position, run that step, append
//! what happened, derive again.

use std::time::Duration;

use super::event::Event;
use super::position::{Facts, Position, place};
use super::step::{Outcome, ParkReason, ParkReport, Step};
use crate::ports::PortError;
use crate::ports::git::{Git, MergeMain, Worktree};
use crate::ports::github::{GitHub, OpenPr, PrRead, ReviewStatus};
use crate::ports::job_runner::{JobKind, JobOutput, JobResult, JobRunner, JobSpec, JobState};
use crate::store::{ReviewKind, Store, StoreError, Ticket};
use crate::types::{JobId, RunId, TicketId};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// The name this conductor claims tickets under. One per lane.
    pub holder: String,
    /// The host this conductor runs on.
    pub host: String,
    /// How long a claim lasts without renewal. Renewed at every step.
    pub lease: Duration,
}

pub struct Conductor<'a> {
    pub store: &'a Store,
    pub github: &'a dyn GitHub,
    pub jobs: &'a dyn JobRunner,
    pub git: &'a dyn Git,
    pub config: Config,
}

/// How one pass of the conductor over a ticket ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub outcome: Outcome,
    /// The rounds that started in this pass and must be reported to the
    /// roles: every round from round 4 on.
    pub alerts: Vec<u32>,
}

#[derive(Debug, thiserror::Error)]
pub enum ConductorError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Port(#[from] PortError),
    #[error("event {seq} ({name}) cannot be read: {source}")]
    BadEvent {
        seq: i64,
        name: String,
        source: serde_json::Error,
    },
    #[error("the record puts the ticket at a step that needs {0}, and has none")]
    Missing(&'static str),
}

/// Why a step did not finish: a park is an outcome, an error is not.
enum Halt {
    Park(ParkReport),
    Error(ConductorError),
}

impl<E: Into<ConductorError>> From<E> for Halt {
    fn from(error: E) -> Halt {
        Halt::Error(error.into())
    }
}

fn need<'a, T>(fact: &'a Option<T>, name: &'static str) -> Result<&'a T, Halt> {
    fact.as_ref()
        .ok_or(Halt::Error(ConductorError::Missing(name)))
}

impl Conductor<'_> {
    /// Run the ticket as far along the common path as it will go now. Safe to
    /// call again at any time: the position is derived afresh on every pass.
    pub fn run(&self, id: TicketId) -> Result<Report, ConductorError> {
        let ticket = self.store.ticket(id)?;
        let run = self.store.start_run(id, &self.config.host)?;
        let result = self.drive(&ticket, run);
        let outcome = match &result {
            Ok(report) => report.outcome.name(),
            Err(_) => "error",
        };
        self.store.end_run(run, outcome)?;
        result
    }

    fn drive(&self, ticket: &Ticket, run: RunId) -> Result<Report, ConductorError> {
        let mut alerts = Vec::new();
        loop {
            let facts = Facts::fold(&self.events(ticket.id)?);
            let pr = self.read_pr(ticket, &facts)?;
            let derived = place(ticket.kind, &facts, pr.as_ref());
            if derived.rounds.alert {
                alerts.push(derived.rounds.round);
            }
            if derived.position != Position::Finished {
                self.hold_claim(ticket.id)?;
            }
            let outcome = match derived.position {
                Position::Finished => Outcome::Done,
                Position::Wait { step, on } => Outcome::Wait { step, on },
                Position::Park(report) => Outcome::Park(report),
                Position::Run(step) => match self.step(step, ticket, run, &facts) {
                    Ok(()) => continue,
                    Err(Halt::Park(report)) => Outcome::Park(report),
                    Err(Halt::Error(error)) => return Err(error),
                },
            };
            if let Outcome::Park(report) = &outcome {
                self.append(ticket.id, &Event::Parked(report.clone()))?;
            }
            return Ok(Report { outcome, alerts });
        }
    }

    /// Renew this conductor's claim, or take the ticket when nobody holds it.
    /// Fails when another holder has a live claim.
    fn hold_claim(&self, ticket: TicketId) -> Result<(), StoreError> {
        let Config { holder, lease, .. } = &self.config;
        if !self.store.renew_claim(ticket, holder, *lease)? {
            self.store.claim(ticket, holder, *lease)?;
        }
        Ok(())
    }

    fn events(&self, ticket: TicketId) -> Result<Vec<Event>, ConductorError> {
        let rows = self.store.events(ticket)?;
        let read = |row| {
            Event::from_row(&row).map_err(|source| ConductorError::BadEvent {
                seq: row.seq,
                name: row.name,
                source,
            })
        };
        rows.into_iter().map(read).collect()
    }

    fn append(&self, ticket: TicketId, event: &Event) -> Result<(), ConductorError> {
        let (name, payload) = event.to_row().map_err(StoreError::Json)?;
        self.store.append_event(ticket, &name, &payload)?;
        Ok(())
    }

    /// Read the PR once it is open and until the record shows it merged.
    fn read_pr(&self, ticket: &Ticket, facts: &Facts) -> Result<Option<PrRead>, PortError> {
        match (facts.pr, &facts.pushed, facts.merged || facts.finished) {
            (Some(pr), Some(pushed), false) => {
                Ok(Some(self.github.read_pr(&ticket.repo, pr, pushed)?))
            }
            _ => Ok(None),
        }
    }

    fn step(&self, step: Step, ticket: &Ticket, run: RunId, facts: &Facts) -> Result<(), Halt> {
        let job = |kind, worktree: &Worktree, brief, findings| {
            let spec = JobSpec {
                ticket: ticket.id,
                kind,
                worktree: worktree.path.clone(),
                brief,
                findings,
            };
            self.job(step, run, &spec)
        };
        let brief = format!("{}\n\n{}", ticket.title, ticket.body);
        let event = match step {
            Step::Claim => {
                let worktree = self.git.worktree(&ticket.repo, ticket.id)?;
                if let MergeMain::Conflict { paths } = self.git.merge_main(&worktree)? {
                    return Err(Halt::Park(ParkReport {
                        step,
                        reason: ParkReason::MergeConflict,
                        seen: format!("merging main conflicts in {}", paths.join(", ")),
                        logs: Vec::new(),
                    }));
                }
                Event::Claimed {
                    holder: self.config.holder.clone(),
                    worktree,
                }
            }
            Step::Diagnose => {
                let worktree = need(&facts.worktree, "a worktree")?;
                let (job, result) = job(JobKind::Diagnose, worktree, brief, Vec::new())?;
                Event::Diagnosed {
                    job,
                    report: result.log,
                }
            }
            Step::Build => {
                let worktree = need(&facts.worktree, "a worktree")?;
                let brief = match &facts.diagnosis {
                    Some(report) => format!("{brief}\n\nDiagnosis report: {report}"),
                    None => brief,
                };
                let (job, _) = job(JobKind::Build, worktree, brief, Vec::new())?;
                let message = format!("{}: {}", ticket.id, ticket.title);
                let commit = self.git.commit(worktree, &message)?;
                Event::Built { job, commit }
            }
            Step::Check => {
                let worktree = need(&facts.worktree, "a worktree")?;
                let commit = need(&facts.head, "a commit")?.clone();
                let (job, _) = job(JobKind::Check, worktree, brief, Vec::new())?;
                Event::Checked { job, commit }
            }
            Step::Push => {
                let commit = self.git.push(need(&facts.worktree, "a worktree")?)?;
                Event::Pushed { commit }
            }
            Step::OpenPr => {
                let pr = self.github.open_pr(&OpenPr {
                    repo: ticket.repo.clone(),
                    branch: need(&facts.worktree, "a worktree")?.branch.clone(),
                    head: need(&facts.pushed, "a pushed commit")?.clone(),
                    title: ticket.title.clone(),
                    body: ticket.body.clone(),
                })?;
                Event::PrOpened { pr }
            }
            // The position is "run wait-CI" only once the PR read shows every
            // check green on the pushed commit, so all that is left is to say so.
            Step::WaitCi => Event::CiPassed {
                commit: need(&facts.pushed, "a pushed commit")?.clone(),
            },
            Step::Review => {
                let worktree = need(&facts.worktree, "a worktree")?;
                let commit = need(&facts.head, "a commit")?.clone();
                let (job, result) = job(JobKind::Review, worktree, brief, Vec::new())?;
                let JobOutput::Review { findings } = result.output else {
                    return Err(unusable(step, JobKind::Review, result));
                };
                let (review, findings) = self.store.record_review(
                    ticket.id,
                    ReviewKind::Code,
                    &commit,
                    job,
                    &findings,
                )?;
                Event::Reviewed {
                    job,
                    review,
                    commit,
                    findings,
                }
            }
            Step::Fix => {
                let worktree = need(&facts.worktree, "a worktree")?;
                let findings = self.store.open_findings(ticket.id)?;
                let round = facts.fixes + 1;
                let (job, _) = job(JobKind::Fix, worktree, brief, findings)?;
                let message = format!("{}: fix review findings, round {round}", ticket.id);
                let commit = self.git.commit(worktree, &message)?;
                Event::Fixed { job, commit, round }
            }
            Step::Verify => {
                let worktree = need(&facts.worktree, "a worktree")?;
                let commit = need(&facts.head, "a commit")?.clone();
                let findings = self.store.open_findings(ticket.id)?;
                let (job, result) = job(JobKind::Verify, worktree, brief, findings.clone())?;
                let JobOutput::Verify { open } = result.output else {
                    return Err(unusable(step, JobKind::Verify, result));
                };
                for finding in findings
                    .iter()
                    .filter(|finding| !open.contains(&finding.id))
                {
                    self.store.close_finding(finding.id)?;
                }
                Event::Verified { job, commit, open }
            }
            Step::Merge => {
                let pr = *need(&facts.pr, "a pull request")?;
                let head = need(&facts.pushed, "a pushed commit")?;
                self.github
                    .post_status(&ticket.repo, head, ReviewStatus::Approved)?;
                let commit = self.github.merge(&ticket.repo, pr, head)?;
                Event::Merged { pr, commit }
            }
            Step::AfterMerge => {
                let unblocked = self.store.close_ticket(ticket.id)?;
                self.append(ticket.id, &Event::AfterMerge { unblocked })?;
                self.store.release_claim(ticket.id, &self.config.holder)?;
                return Ok(());
            }
        };
        Ok(self.append(ticket.id, &event)?)
    }

    /// Start a job, wait for it and record it. A job that fails parks the step.
    fn job(&self, step: Step, run: RunId, spec: &JobSpec) -> Result<(JobId, JobResult), Halt> {
        let kind = spec.kind;
        let handle = self.jobs.start(spec)?;
        let job = self.store.start_job(run, kind, &handle.0)?;
        let state = self.jobs.wait(&handle)?;
        let result = self.jobs.result(&handle)?;
        self.store
            .finish_job(job, state, &result.log, result.tokens)?;
        match state {
            JobState::Succeeded => Ok((job, result)),
            JobState::Failed => Err(Halt::Park(ParkReport {
                step,
                reason: ParkReason::JobFailed,
                seen: format!("the {kind} job failed"),
                logs: vec![result.log],
            })),
        }
    }
}

fn unusable(step: Step, kind: JobKind, result: JobResult) -> Halt {
    Halt::Park(ParkReport {
        step,
        reason: ParkReason::JobFailed,
        seen: format!("the {kind} job ended without {kind} output"),
        logs: vec![result.log],
    })
}
