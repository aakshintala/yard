//! The repo's `host_checks`: a check that runs on a named host before the
//! merge, for a head whose diff with main touches its paths (repos.md
//! section 2, t-917).

use super::*;
use crate::config::HostCheck;

/// The lines of a failed host check's output its park's `seen` carries.
const HOST_CHECK_SEEN_LINES: usize = 20;

/// How a check's host was not there.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Lost {
    /// Its worker was not connected, or was refused, when the check was due.
    BeforeStart,
    /// Its worker went away after the check started.
    Host,
    /// Its worker is there and the check's job is not.
    Job,
}

/// The hosts a pass reaches besides its own, for a host check.
pub trait OtherHosts {
    /// Call `run` once with `host`'s git and job runner. A check job the
    /// runner starts takes a build slot on `host`, ahead of builds, and a
    /// wait for one is noted as a wait on the host check `check`. An error,
    /// with `run` not called, when `host` is not in the fleet or its worker
    /// does not answer.
    fn on_host(
        &self,
        host: &str,
        check: &str,
        run: &mut dyn FnMut(&dyn Git, &dyn JobRunner),
    ) -> Result<(), PortError>;

    /// Whether `ticket` is to start no further job where it is placed, so
    /// that `yardd` can move it.
    fn yields(&self, _ticket: TicketId) -> Result<bool, StoreError> {
        Ok(false)
    }

    /// Keeps any ticket from being noted to move while the guard lives, so
    /// that what [`Self::yields`] said still holds when a job is reserved.
    fn hold_notes(&self) -> Option<std::sync::MutexGuard<'_, ()>> {
        None
    }

    /// Whether `host` is in the fleet, connected or not.
    fn in_fleet(&self, _host: &str) -> bool {
        true
    }
}

impl Conductor<'_> {
    /// Run each of the repo's host checks the pushed head's diff with main
    /// calls for, and that has no receipt for the head and its base, on
    /// its host. `Ok` once every one due has passed. A failure reads as a
    /// failed local check: `check.failed` is recorded and the first fix runs
    /// on the ticket's own host; if the same check fails again after it, the
    /// ticket is marked for the check's host as a diagnosis marks it (t-823),
    /// and one that cannot be marked parks `ci_failed`. A host whose worker is not connected, or
    /// was refused, is a wait on the host, as is a wait for its build slot
    /// (parks.md section 1, t-1471). A host lost while the check ran waits
    /// too, and parks `environment` the second time in a row on one head;
    /// a host out of the fleet parks `environment` at once.
    pub(super) fn host_checks(
        &self,
        ticket: &Ticket,
        run: RunId,
        facts: &Facts,
        step: Step,
        pr: Option<&PrRead>,
    ) -> Result<(), Halt> {
        let _position = run_job::PositionGuard::new(ticket.id, facts.placements);
        let host_checks = self.settings().host_checks();
        if host_checks.is_empty() {
            return Ok(());
        }
        let worktree = need(&facts.worktree, "a worktree")?;
        let pushed = need(&facts.pushed, "a pushed commit")?;
        // The pushed head's own diff, not the worktree's: the worktree may
        // have moved off what was pushed, and the check judges the push.
        let changed = self.git.pushed_paths(worktree, &pushed.0)?;
        let running = self.store.unfinished_job(ticket.id, JobKind::Check)?;
        let mut running_check = None;
        if let Some(job) = &running
            && job.handle.is_some()
            && job.commit.as_ref() == Some(pushed)
            // A local merge check is not a remote host check to adopt or stop.
            && self.store.job_host(&job.key)?.as_deref() != Some(self.host.as_str())
        {
            let host = self.store.job_host(&job.key)?;
            let producer = self.store.job_producer(job.id)?;
            let candidates: Vec<_> = host_checks
                .iter()
                .filter(|check| {
                    Some(check.host.as_str()) == host.as_deref()
                        && check.applies(&self.host, &changed)
                        && producer
                            .as_ref()
                            .is_none_or(|id| *id == host_check_identity(check))
                })
                .collect();
            if candidates.len() == 1 {
                running_check = Some(candidates[0]);
            } else if let (Some(others), Some(host)) = (self.others, host) {
                // An older unlabelled job or changed configuration must not
                // give an arbitrary check a receipt. Stop it and rerun safely.
                self.takes_lane_back().map_err(Halt::Error)?;
                let mut stopped = None;
                others
                    .on_host(&host, "", &mut |_, jobs| {
                        stopped = Some(jobs.stop(&job.key));
                    })
                    .map_err(|error| Halt::Error(error.into()))?;
                stopped.ok_or(Halt::Error(ConductorError::Missing("a host check runner")))??;
                self.finish_stopped(
                    job.id,
                    &job.key,
                    "discarded: host check identity is ambiguous",
                )?;
            } else {
                return Err(Halt::Error(ConductorError::Missing(
                    "a runner or host for the running host check",
                )));
            }
        }
        let mut due = Vec::new();
        for check in &host_checks {
            if !check.applies(&self.host, &changed) {
                continue;
            }
            let adopting = running_check.is_some_and(|running| std::ptr::eq(running, check));
            let ready = check.after.as_ref().is_none_or(|name| {
                matches!(pr, Some(PrRead::Ready(snapshot)) if snapshot.head == *pushed && {
                    let mut named = snapshot.checks.iter().filter(|ci| ci.name == *name).peekable();
                    named.peek().is_some() && named.all(|ci| ci.state == CheckState::Passed)
                })
            });
            if step != Step::WaitCi || adopting || ready {
                if adopting {
                    due.insert(0, check);
                } else {
                    due.push(check);
                }
            }
        }
        if due.is_empty() {
            return Ok(());
        }
        let base = self.git.merge_base(worktree, pushed)?;
        let tree = self.git.tree(worktree, pushed)?;
        for check in due {
            let key = host_check_receipt(&ticket.repo, check, &tree, pushed, base.as_ref());
            // Keyed on the head and base themselves, so no window applies.
            if self.store.receipt(&key, Duration::MAX)?.is_some() {
                continue;
            }
            // Recovery may have ended a later attempt while no pass was
            // waiting to count it. The earlier loss supplies this step's
            // identity; do not count its own job again after one reboot.
            if let Some((commit, counted)) = self.lost_check(ticket.id, step, &check.host)?
                && commit == *pushed
                && let Some(job) = self
                    .store
                    .jobs(ticket.id)?
                    .into_iter()
                    .rev()
                    .find(|job| job.kind == JobKind::Check)
                && counted.is_none_or(|counted| job.id.0 > counted.0)
                && job.commit.as_ref() == Some(pushed)
                && matches!(
                    job.log.as_deref(),
                    Some(crate::store::LOST_UNREAD | crate::store::LOST_ON_REGISTER)
                )
                && self.store.job_host(&job.key)?.as_deref() == Some(check.host.as_str())
            {
                return Err(unreachable(
                    step,
                    check,
                    "its worker or the check's job was lost twice in a row while the check ran"
                        .into(),
                ));
            }
            let Some(others) = self.others else {
                return Err(Halt::Error(ConductorError::NeedsYardd {
                    ticket: ticket.id,
                    step,
                }));
            };
            // A ticket that is to move starts no check either.
            if others.yields(ticket.id)? {
                return Err(Halt::Wait(step, Wait::Moving));
            }
            // The check is work: the ticket counts before any of it starts.
            if !self.takes_lane_back().map_err(Halt::Error)? {
                return Err(Halt::Wait(step, Wait::Lane));
            }
            // Before the checkout is made, so a check that never passes still
            // leaves its host named for the close and the sweeps (t-1065).
            if !self.store.made_hosts(ticket.id)?.contains(&check.host) {
                let host = check.host.clone();
                self.append(ticket.id, &Event::CheckWorktreeMade { host })?;
            }
            let mut ran = None;
            let reached = others.on_host(&check.host, &check.name, &mut |git, jobs| {
                let there = Conductor {
                    told_main_red: Default::default(),
                    store: self.store,
                    code_host: self.code_host,
                    jobs,
                    git,
                    holder: self.holder.clone(),
                    host: check.host.clone(),
                    passes: self.passes.clone(),
                    repo: self.repo.clone(),
                    config: self.settings().config(),
                    fresh: None,
                    hosts: None,
                    // Its job start asks again whether the ticket is to move.
                    others: self.others,
                    retake: None,
                };
                ran = Some(there.host_check_there(ticket, run, step, check, pushed));
            });
            // `run` is called only for a host that is connected and
            // accepted, so this says how the host was at the start.
            let started = ran.is_some();
            let ran = match reached {
                Ok(()) => ran.unwrap_or(Ok(None)),
                Err(error) => Err(Halt::Error(error.into())),
            };
            match ran {
                Ok(Some(Ran::Passed(job))) => {
                    self.store.write_receipt(&key, job)?;
                }
                Ok(Some(Ran::Failed { job, result })) => {
                    return Err(self.host_check_failed(ticket, step, check, pushed, job, result)?);
                }
                Ok(None) => {
                    return Err(unreachable(
                        step,
                        check,
                        "it gave no checkout of the head".into(),
                    ));
                }
                // The host went away, or it is there and no longer has the
                // check's job (`run_job`'s wait on a lost job).
                Err(
                    halt @ (Halt::Error(ConductorError::Port(PortError::HostDown { .. }))
                    | Halt::Wait(_, Wait::HostDown(_))),
                ) => {
                    if !others.in_fleet(&check.host) {
                        return Err(unreachable(step, check, "it is not in the fleet".into()));
                    }
                    let lost = match (started, halt) {
                        (false, _) => Lost::BeforeStart,
                        (true, Halt::Wait(..)) => Lost::Job,
                        (true, _) => Lost::Host,
                    };
                    return Err(self.host_lost(ticket.id, step, check, pushed, lost)?);
                }
                Err(Halt::Error(ConductorError::Port(PortError::RateLimited {
                    message, ..
                }))) => {
                    return Err(Halt::Wait(
                        step,
                        Wait::HostCheck {
                            check: check.name.clone(),
                            host: check.host.clone(),
                            detail: message,
                        },
                    ));
                }
                Err(halt) => return Err(halt),
            }
        }
        Ok(())
    }

    /// What a pass halts with when the check's host is not there. A host
    /// gone before the check started is a wait and is never counted, so a
    /// deploy parks nothing. One lost after it started is recorded, and
    /// parks on the second in a row for this step, head and host. A job
    /// found gone after the loss of its host was counted is that same loss,
    /// so one reboot counts once.
    fn host_lost(
        &self,
        ticket: TicketId,
        step: Step,
        check: &HostCheck,
        pushed: &CommitSha,
        lost: Lost,
    ) -> Result<Halt, Halt> {
        let wait = Halt::Wait(step, Wait::HostDown(check.host.clone()));
        if lost == Lost::BeforeStart {
            return Ok(wait);
        }
        let jobs = self.store.jobs(ticket)?;
        let job = jobs.iter().rfind(|job| job.kind == JobKind::Check);
        let job = job.map(|job| job.id);
        match self.lost_check(ticket, step, &check.host)? {
            Some((commit, counted)) if commit == *pushed => {
                if lost == Lost::Job && counted == job {
                    return Ok(wait);
                }
                Ok(unreachable(
                    step,
                    check,
                    "its worker or the check's job was lost twice in a row while the check ran"
                        .into(),
                ))
            }
            _ => {
                let lost = Event::HostCheckLost {
                    step,
                    commit: pushed.clone(),
                    host: check.host.clone(),
                    job,
                };
                self.append(ticket, &lost)?;
                Ok(wait)
            }
        }
    }

    /// The head and job of the last check of `step` that lost `host`, with
    /// no check of the step completed on that host and no unpark since.
    fn lost_check(
        &self,
        ticket: TicketId,
        step: Step,
        host: &str,
    ) -> Result<Option<(CommitSha, Option<JobId>)>, Halt> {
        let mut lost = None;
        let names = ["host_check.lost", "host_check.completed", UNPARKED];
        for event in self.events_named(ticket, &names)? {
            match event {
                Event::HostCheckLost {
                    step: at,
                    commit,
                    host: on,
                    job,
                } if at == step && on == host => lost = Some((commit, job)),
                Event::HostCheckCompleted { step: at, host: on } if at == step && on == host => {
                    lost = None;
                }
                Event::Unparked { .. } => lost = None,
                _ => {}
            }
        }
        Ok(lost)
    }

    /// A check of `step` ran to its end on this conductor's host: a loss of
    /// the host recorded before it no longer counts.
    fn host_check_completed(&self, ticket: TicketId, step: Step) -> Result<(), Halt> {
        if self.lost_check(ticket, step, &self.host)?.is_some() {
            let host = self.host.clone();
            self.append(ticket, &Event::HostCheckCompleted { step, host })?;
        }
        Ok(())
    }

    /// At the close, before the ticket's own worktree goes: remove its
    /// worktrees on each other host a host check of it made a checkout on, the `<ticket>-check` scratch checkout
    /// with them, so a closed ticket holds no disk there (t-1065). Each is
    /// recorded as `after_merge.check_worktree_removed`. A host that does not
    /// answer is skipped and left unrecorded: its next registration, or
    /// yardd's next start for a host it runs in-process, removes them.
    pub(super) fn remove_check_worktrees(
        &self,
        ticket: &Ticket,
        facts: &Facts,
    ) -> Result<(), Halt> {
        let Some(others) = self.others else {
            return Ok(());
        };
        let checks = self.settings().host_checks();
        let mut done: Vec<&str> = facts
            .check_worktrees_removed
            .iter()
            .map(String::as_str)
            .collect();
        // The hosts a check made a checkout on, whether or not the repo's
        // config still names them or the check passed.
        let made = self.store.check_hosts(ticket.id)?;
        for host in made.iter().map(String::as_str) {
            if host == self.host || done.contains(&host) {
                continue;
            }
            let check = checks.iter().find(|check| check.host == host);
            let check = check.map_or("", |check| check.name.as_str());
            done.push(host);
            let mut removed = None;
            let reached = others.on_host(host, check, &mut |git, _| {
                removed = Some(git.remove_worktree(&ticket.repo, ticket.id));
            });
            match (reached, removed) {
                (Ok(()), Some(Ok(_))) => {
                    let host = host.to_string();
                    self.append(ticket.id, &Event::CheckWorktreeRemoved { host })?;
                }
                (Err(PortError::HostDown { .. }), _) | (Ok(()), None) => {}
                (Ok(()), Some(Err(PortError::HostDown { .. }))) => {}
                (Err(error), _) | (Ok(()), Some(Err(error))) => {
                    return Err(Halt::Error(error.into()));
                }
            }
        }
        Ok(())
    }

    /// On the check's host, as a conductor with its git and job runner:
    /// check out the pushed head in a scratch checkout there, apart from the
    /// ticket's own worktree, so work an earlier job left on the host is
    /// neither used nor changed, and run the check. `None` when the host
    /// does not hold the head.
    fn host_check_there(
        &self,
        ticket: &Ticket,
        run: RunId,
        step: Step,
        check: &HostCheck,
        pushed: &CommitSha,
    ) -> Result<Option<Ran>, Halt> {
        // A check of this head still running there is adopted, not given a
        // new checkout: putting the tree at the commit again would clean out
        // files the live check is using (the adoption never reads the path).
        let unfinished = self
            .store
            .unfinished_job(ticket.id, JobKind::Check)?
            .filter(|job| job.handle.is_some());
        // One of another head is stopped before the tree is put at the new
        // one: its files are under that job until it ends.
        if let Some(job) = unfinished
            .as_ref()
            .filter(|job| job.commit.as_ref() != Some(pushed))
        {
            self.jobs.stop(&job.key)?;
            let started = job.commit.as_ref().map_or("an unrecorded commit", |c| &c.0);
            let log = format!("discarded: started on {started}, not {}", pushed.0);
            self.finish_stopped(job.id, &job.key, &log)?;
        }
        let running = unfinished.is_some_and(|job| job.commit.as_ref() == Some(pushed));
        let worktree = match running {
            true => Worktree {
                path: PathBuf::new(),
                branch: String::new(),
            },
            false => {
                let Some(worktree) = self.git.scratch_checkout(&ticket.repo, ticket.id, pushed)?
                else {
                    return Ok(None);
                };
                worktree
            }
        };
        let spec = JobSpec {
            edit: false,
            models: None,
            quota: Default::default(),
            not_harness: Vec::new(),
            head: None,
            token: None,
            ticket: ticket.id,
            ticket_kind: ticket.kind,
            kind: JobKind::Check,
            worktree: worktree.path.clone(),
            brief: String::new(),
            revision: ticket.revision,
            findings: Vec::new(),
            authors: Vec::new(),
            family_preference: None,
            builder: None,
            tier: self.tier(ticket.id, step, JobKind::Check)?,
            repair: None,
            check_log: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            builds: None,
            slot: None,
            command: Some(crate::ports::job_runner::CheckCommand::new(&check.command)),
            lane: Default::default(),
            token_limit: None,
            build_only: false,
            failed_first: Vec::new(),
            compare_base: false,
        };
        let (job, state, result, _) =
            self.run_host_check_job(step, run, &spec, pushed, &host_check_identity(check))?;
        // Before the job's end and its receipt: a pass stopped after either
        // is not run again for this check, so a loss still counted then
        // would stay counted. Stopped before this, the job is unfinished
        // and the next pass adopts it.
        self.host_check_completed(ticket.id, step)?;
        // The job's end is written with the pass's next fenced write, and a
        // pass that waits on CI writes none: left open, the next pass would
        // adopt this job for a new base. A check is judged on its result.
        self.store
            .finish_job_using(job, state, &result.log, None, &result.usage)?;
        if state != JobState::Failed {
            return Ok(Some(Ran::Passed(job)));
        }
        Ok(Some(Ran::Failed {
            job,
            result: Box::new(result),
        }))
    }

    /// Whether a build or fix job ended done after a failure of the host
    /// check `name`, on a head other than `head`, recorded since the last unpark with a ruling: the one
    /// fix made without the check's host has been tried.
    fn fixed_since_failure(
        &self,
        ticket: TicketId,
        name: &str,
        head: &CommitSha,
    ) -> Result<bool, Halt> {
        let mut first = None;
        for event in self.events_named(ticket, &["host_check.failed", UNPARKED])? {
            match event {
                Event::HostCheckFailed {
                    job, commit, check, ..
                } if check == name && commit != *head => {
                    first.get_or_insert(job);
                }
                Event::Unparked {
                    ruling: Some(_), ..
                } => first = None,
                _ => {}
            }
        }
        let Some(first) = first else {
            return Ok(false);
        };
        Ok(self.store.jobs(ticket)?.iter().any(|job| {
            matches!(job.kind, JobKind::Build | JobKind::Fix)
                && job.id > first
                && job.state == Some(JobState::Succeeded)
        }))
    }

    /// What the fix of `failure` is told when it is a host check's: the check,
    /// its host, and that it may not reproduce here. `None` for any other
    /// failed check, and on the check's host itself.
    pub(super) fn host_failure_note(
        &self,
        ticket: TicketId,
        failure: &CheckFailed,
    ) -> Result<Option<String>, Halt> {
        let failed = self.store.events_keyed(
            ticket,
            &["host_check.failed"],
            EventKey::Job,
            failure.job.0,
        )?;
        let events = self.counted(failed)?;
        Ok(events.into_iter().find_map(|event| match event {
            Event::HostCheckFailed { check, host, .. } if host != self.host => Some(format!(
                "## The failed check ran on another host\n\nIt is the host check `{check}`, run \
                 on the host `{host}`, not the local check here, and the failure may not \
                 reproduce on this host. Fix it from the output given with the failed check, and \
                 do not spend your time trying to reproduce it."
            )),
            _ => None,
        }))
    }

    /// A host check that ended failed on `pushed`. One that did not run to
    /// a result parks `job_failed`. A failure reads as a failed local check:
    /// `check.failed` is recorded, with `host_check.failed`. The first one of
    /// this check sets no mark: the job that made the head fixes it on the
    /// ticket's own host from the output. One after that fix, or of a ticket
    /// already marked for the host, is recorded with the ticket marked for the
    /// check's host in one write, so the fix runs there, where it reproduces.
    /// A host the ticket cannot be marked for then parks `ci_failed` with the
    /// last 20 lines of the output.
    fn host_check_failed(
        &self,
        ticket: &Ticket,
        step: Step,
        check: &HostCheck,
        pushed: &CommitSha,
        job: JobId,
        result: Box<JobResult>,
    ) -> Result<Halt, Halt> {
        let exit = match &result.output {
            JobOutput::Check { exit, .. } => exit.as_str(),
            _ => "",
        };
        if exit.trim() == "exit 75"
            && let Some(wait) = self.blocked_on_slots(step, ticket.id, job, &result.log)?
        {
            return Ok(wait);
        }
        let short = &pushed.0[..pushed.0.len().min(7)];
        let name = &check.name;
        let host = &check.host;
        if !matches!(
            CheckEnd::of(exit),
            CheckEnd::Passed | CheckEnd::Failed | CheckEnd::TimedOut
        ) {
            let exit = match exit {
                "" => "no exit recorded",
                exit => exit,
            };
            let refusal = super::checks::refusal_line(exit, &result.log)
                .map(|line| format!("\n{line}"))
                .unwrap_or_default();
            return Ok(Halt::Park(ParkReport {
                step,
                reason: ParkReason::JobFailed,
                seen: format!(
                    "the host check {name} on {host} did not run to a result on {short}: {exit}{refusal}",
                    host = crate::config::shown_host(host)
                ),
                logs: vec![result.log],
            }));
        }
        let output = last_lines(&read_report(&result.log), HOST_CHECK_SEEN_LINES);
        let seen = format!(
            "the host check {name} failed on {host} on {short}:\n{output}",
            host = crate::config::shown_host(host)
        );
        let park = |seen: String, log: String| {
            Halt::Park(ParkReport {
                step,
                reason: ParkReason::CiFailed,
                seen,
                logs: vec![log],
            })
        };
        let (tests, running) = failure_of(&result.output);
        let failed = Event::CheckFailed {
            job,
            commit: pushed.clone(),
            named: !tests.is_empty(),
            tests,
            running,
            log: result.log.clone(),
        };
        let recorded = Event::HostCheckFailed {
            job,
            commit: pushed.clone(),
            check: name.clone(),
            host: host.clone(),
        };
        let marked = ticket.host_mark.as_deref() == Some(host.as_str());
        if !marked && !self.fixed_since_failure(ticket.id, name, pushed)? {
            let rows = [row(&failed)?, row(&recorded)?];
            self.store.append_held_all(self.held(ticket.id), &rows)?;
            return Ok(Halt::Superseded);
        }
        self.append(ticket.id, &recorded)?;
        let names = format!(
            "the host check {name} failed on {host}",
            host = crate::config::shown_host(host)
        );
        match self.mark_placed(ticket, host, &names, |refusal| {
            refusal.is_none().then(|| failed.clone())
        }) {
            Err(halt) => Err(halt),
            Ok(None) => Ok(Halt::Wait(step, Wait::Marked(host.clone()))),
            Ok(Some(refusal)) => Ok(park(format!("{seen}\n{refusal}"), result.log)),
        }
    }
}

/// What a host check did on its host.
enum Ran {
    /// It passed: the check job.
    Passed(JobId),
    /// It ended failed: the job and its result.
    Failed { job: JobId, result: Box<JobResult> },
}

/// The park for a host check whose host cannot run it now: `environment`,
/// for the coordinator, naming the host and the check. Unpark runs it
/// again.
fn unreachable(step: Step, check: &HostCheck, why: String) -> Halt {
    Halt::Park(ParkReport {
        step,
        reason: ParkReason::Environment,
        seen: format!(
            "the host check {} cannot run on {}: {why}",
            check.name, check.host
        ),
        logs: Vec::new(),
    })
}

/// Identify an in-flight host check independently of its CI dependency.
fn host_check_identity(check: &HostCheck) -> String {
    format!(
        "host_check:{}",
        command_hash(&[check.name.clone(), check.command.clone()])
    )
}

/// The receipt of `check` passed on `head` over `base`: on the head's tree,
/// the check's name and command, and the head and base themselves, on the
/// check's host (pipeline.md section 5).
fn host_check_receipt(
    repo: &str,
    check: &HostCheck,
    tree: &str,
    head: &CommitSha,
    base: Option<&CommitSha>,
) -> ReceiptKey {
    let parts = [
        "host_check".to_string(),
        check.name.clone(),
        check.command.clone(),
        format!("head={}", head.0),
        format!(
            "base={}",
            base.map(|base| base.0.as_str()).unwrap_or_default()
        ),
    ];
    ReceiptKey {
        repo: repo.to_string(),
        tree: tree.to_string(),
        command_hash: command_hash(&parts),
        tools: String::new(),
        host: check.host.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check() -> HostCheck {
        HostCheck {
            name: "macos".into(),
            host: "mac".into(),
            paths: Vec::new(),
            command: "cargo test".into(),
            after: None,
        }
    }

    /// The receipt is keyed on the head and on the base, so a new head or a
    /// new base is checked again.
    #[test]
    fn the_receipt_key_changes_with_the_head_and_the_base() {
        let (h1, h2) = (CommitSha("h1".into()), CommitSha("h2".into()));
        let (b1, b2) = (CommitSha("b1".into()), CommitSha("b2".into()));
        let key = |head, base| host_check_receipt("r", &check(), "t", head, Some(base));
        let same = key(&h1, &b1);
        assert_eq!(same, key(&h1, &b1));
        assert_ne!(same, key(&h2, &b1));
        assert_ne!(same, key(&h1, &b2));
    }
}
