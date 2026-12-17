//! The repo's `host_checks`: a check that runs on a named host before the
//! merge, for a head whose diff with main touches its paths (repos.md
//! section 2, t-917).

use super::*;
use crate::config::HostCheck;

/// The lines of a failed host check's output its park's `seen` carries.
const HOST_CHECK_SEEN_LINES: usize = 20;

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
}

impl Conductor<'_> {
    /// Run each of the repo's host checks the pushed head's diff with main
    /// calls for, and that has no receipt for the head and its base, on
    /// its host. `Ok` once every one due has passed. A failure parks
    /// `ci_failed` (t-823, the fix round on the named host, has not
    /// landed); a host out of the fleet or whose worker does not answer
    /// parks `environment`; a wait for its build slot is a wait.
    pub(super) fn host_checks(
        &self,
        ticket: &Ticket,
        run: RunId,
        facts: &Facts,
        step: Step,
    ) -> Result<(), Halt> {
        let host_checks = self.settings().host_checks();
        if host_checks.is_empty() {
            return Ok(());
        }
        let worktree = need(&facts.worktree, "a worktree")?;
        let pushed = need(&facts.pushed, "a pushed commit")?;
        let changed = self.git.changed_paths(worktree)?;
        let due: Vec<&HostCheck> = host_checks
            .iter()
            .filter(|check| check.applies(&self.host, &changed))
            .collect();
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
            let Some(others) = self.others else {
                return Err(Halt::Error(ConductorError::NeedsYardd {
                    ticket: ticket.id,
                    step,
                }));
            };
            let branch = ticket.branch.as_deref().unwrap_or(&worktree.branch);
            let mut ran = None;
            let reached = others.on_host(&check.host, &check.name, &mut |git, jobs| {
                let there = Conductor {
                    store: self.store,
                    github: self.github,
                    jobs,
                    git,
                    holder: self.holder.clone(),
                    host: check.host.clone(),
                    passes: self.passes.clone(),
                    repo: self.repo.clone(),
                    config: self.settings().config(),
                    fresh: None,
                    hosts: None,
                    others: None,
                };
                ran = Some(there.host_check_there(ticket, run, step, check, branch, pushed));
            });
            let ran = match reached {
                Ok(()) => ran.unwrap_or(Ok(None)),
                Err(error) => Err(Halt::Error(error.into())),
            };
            match ran {
                Ok(Some(job)) => self.store.write_receipt(&key, job)?,
                Ok(None) => {
                    return Err(unreachable(
                        step,
                        check,
                        "it gave no checkout of the head".into(),
                    ));
                }
                Err(Halt::Error(ConductorError::Port(PortError::HostDown { .. }))) => {
                    return Err(unreachable(
                        step,
                        check,
                        "its worker does not answer, or it is not in the fleet".into(),
                    ));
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

    /// On the check's host, as a conductor with its git and job runner:
    /// check out the pushed head in the ticket's worktree there (saving what
    /// it held uncommitted to the wip ref first) and run the check. The job, when it passed; `None` when the host has no
    /// checkout of the branch.
    fn host_check_there(
        &self,
        ticket: &Ticket,
        run: RunId,
        step: Step,
        check: &HostCheck,
        branch: &str,
        pushed: &CommitSha,
    ) -> Result<Option<JobId>, Halt> {
        let Some(worktree) = self.git.worktree_on(&ticket.repo, ticket.id, branch)? else {
            return Ok(None);
        };
        // The ticket's own worktree on this host may hold work a stay here
        // left: save it to the wip ref before the reset drops it, and clear
        // untracked files so they do not reach the check.
        if self.git.changed(&worktree)? {
            self.git.save_wip(&worktree)?;
        }
        self.git.discard_strays(&worktree, pushed)?;
        self.git.reset(&worktree, pushed)?;
        let spec = JobSpec {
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
            builder: None,
            tier: self.tier(ticket.id, step)?,
            repair: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            builds: None,
            slot: None,
            command: Some(crate::ports::job_runner::CheckCommand::new(&check.command)),
            lane: Default::default(),
            token_limit: None,
        };
        let (job, state, result, _) = self.run_job(step, run, &spec, Some(pushed), false)?;
        // The job's end is written with the pass's next fenced write, and a
        // pass that waits on CI writes none: left open, the next pass would
        // adopt this job for a new base. A check is judged on its result.
        self.store
            .finish_job_using(job, state, &result.log, None, &Default::default())?;
        if state != JobState::Failed {
            return Ok(Some(job));
        }
        let exit = match &result.output {
            JobOutput::Check { exit, .. } => exit.as_str(),
            _ => "",
        };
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
            return Err(Halt::Park(ParkReport {
                step,
                reason: ParkReason::JobFailed,
                seen: format!(
                    "the host check {name} on {host} did not run to a result on {short}: {exit}"
                ),
                logs: vec![result.log],
            }));
        }
        let output = last_lines(&read_report(&result.log), HOST_CHECK_SEEN_LINES);
        Err(Halt::Park(ParkReport {
            step,
            reason: ParkReason::CiFailed,
            seen: format!("the host check {name} failed on {host} on {short}:\n{output}"),
            logs: vec![result.log],
        }))
    }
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
