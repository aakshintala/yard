//! Diagnose and build step arms and the placed author work handoff.
//!
//! Edit this module for diagnose and build step behavior.

use super::*;

impl Conductor<'_> {
    /// [`Self::step`]'s `Diagnose` arm, in its own frame.
    pub(in crate::conductor::drive) fn diagnose_step(
        &self,
        at: StepRun<'_>,
        brief: String,
    ) -> Result<(), Halt> {
        let StepRun {
            step,
            ticket,
            facts,
            ..
        } = at;
        let worktree = need(&facts.worktree, "a worktree")?;
        let brief = self.with_earlier(brief, facts)?;
        let brief = self.with_hosts(brief);
        let (job, result) =
            self.step_job(at, JobKind::Diagnose, worktree, brief, Vec::new(), None)?;
        let JobOutput::Diagnosis(mut verdict) = result.output else {
            return Err(unusable(step, JobKind::Diagnose, result));
        };
        // A test the diagnosis wrote is read from the worktree, so a
        // build on another host has it (review-rounds.md, 2e).
        if let Diagnosis::Confirmed {
            written: true,
            test_patch,
            ..
        } = &mut verdict
        {
            let diff = self.git.worktree_diff(worktree)?;
            let lines = diff.lines().count();
            let fault = match lines {
                0 => Some("said it wrote a test, and the worktree's diff is empty".to_string()),
                n if n > TEST_PATCH_LINES => Some(format!(
                    "said it wrote one test, and the worktree's diff is {n} lines, \
                         more than {TEST_PATCH_LINES}"
                )),
                _ => None,
            };
            if let Some(fault) = fault {
                return Err(Halt::Park(ParkReport {
                    step,
                    reason: ParkReason::JobFailed,
                    seen: format!("the diagnose job {fault}"),
                    logs: vec![result.log],
                }));
            }
            // The test must reach the wip ref, or a build on another
            // host starts without it.
            if let Some(failed) = self.store.held_event(ticket.id, WIP_FAILED) {
                let error = failed["error"].as_str().unwrap_or_default();
                return Err(Halt::Park(ParkReport {
                    step,
                    reason: ParkReason::JobFailed,
                    seen: format!(
                        "the diagnose job wrote a test, and saving the worktree failed: {error}"
                    ),
                    logs: vec![result.log],
                }));
            }
            *test_patch = Some(diff);
        }
        let host = match &verdict {
            Diagnosis::Confirmed {
                local: false,
                host: Some(host),
                ..
            } => Some(host.clone()),
            _ => None,
        };
        let diagnosed = |host_refused| Event::Diagnosed {
            job,
            report: result.log.clone(),
            verdict: Some(verdict.clone()),
            host_refused,
            node: self.job_node(ticket, facts, step, Brief::Diagnose),
        };
        if let Some(host) = host {
            return self.mark_diagnosed(ticket, &host, diagnosed);
        }
        Ok(self.append(ticket.id, &diagnosed(None))?)
    }

    /// [`Self::step`]'s `Build` arm, in its own frame (t-470).
    pub(in crate::conductor::drive) fn build_step(
        &self,
        at: StepRun<'_>,
        brief: String,
    ) -> Result<(), Halt> {
        let StepRun {
            step,
            ticket,
            facts,
            ..
        } = at;
        let worktree = need(&facts.worktree, "a worktree")?;
        let brief = with_diagnosis(
            brief,
            facts,
            self.diagnosis_report(ticket.id)?,
            // A bug never reproduced needs its failing test whatever the
            // ticket's kind.
            bug_ticket(ticket) || matches!(facts.verdict, Some(Diagnosis::Unreproduced { .. })),
        );
        let brief = with_plan(brief, facts);
        // A build job that succeeded after every job the record names
        // is this build's job, its `build.done` lost: a record from
        // before a job ended with its event. Its work is taken, not
        // done again.
        let events = self.store.events(ticket.id)?;
        // A job's start state is written before it runs, so it says nothing
        // about whether the job's end was recorded.
        let last = events
            .iter()
            .filter(|row| row.name != gave_up::START_STATE)
            .filter_map(|row| row.payload["job"].as_i64())
            .max();
        // A job a `nothing_built` park named built nothing, and
        // unparking asks for a build that can act on the guidance:
        // that job is not taken again.
        let spent: Vec<&str> = events
            .iter()
            .filter(|row| row.name == "parked" && row.payload["reason"] == "nothing_built")
            .flat_map(|row| row.payload["logs"].as_array().into_iter().flatten())
            .filter_map(|log| log.as_str())
            .collect();
        let done = self
            .store
            .jobs(ticket.id)?
            .into_iter()
            .rev()
            .find(|job| job.kind == JobKind::Build)
            .filter(|job| job.state == Some(JobState::Succeeded))
            .filter(|job| !self.asked_question(job.id))
            .filter(|job| Some(job.id.0) > last)
            .filter(|job| !spent.contains(&job.log.as_deref().unwrap_or_default()));
        let (job, log) = match done {
            Some(done) => (done.id, done.log.unwrap_or_default()),
            None => {
                // Never touch a worktree an unfinished or retrying build may
                // still own. A fresh build refreshes main before its baseline.
                let idle = self
                    .store
                    .unfinished_job(ticket.id, JobKind::Build)?
                    .is_none();
                let fresh = idle && build_baseline(self.store, ticket.id)?.is_none();
                // An open overlap wait owns this merge until it ends.
                // Check it before touching the worktree or recording
                // another preflight head.
                if fresh
                    && let Some(Position::Wait { step, on }) =
                        self.overlap_holds(ticket.id, step)?
                {
                    return Err(Halt::Wait(step, on));
                }
                // Before the refresh and the baseline, so the test is the
                // branch's first commit on a branch with none.
                if idle {
                    self.commit_diagnosis_test(at, worktree)?;
                }
                if fresh {
                    let before = self.git.current_head(worktree)?;
                    match self.git.merge_main(worktree)? {
                        MergeMain::Merged(commit) => {
                            self.append_new_merge(
                                ticket.id,
                                worktree,
                                &before,
                                &commit,
                                |commit| Event::BuildMainRefreshed { commit },
                            )?;
                            return Ok(());
                        }
                        MergeMain::Conflict { main, paths } => {
                            // Past `before` when the merge had to commit a
                            // stopped job's work first.
                            let commit = self.git.current_head(worktree)?;
                            self.append(ticket.id, &Event::BuildMainRefreshed { commit })?;
                            self.start_merge_repair(
                                ticket.id,
                                step,
                                worktree,
                                main,
                                paths,
                                (Vec::new(), Vec::new()),
                            )?;
                            return Ok(());
                        }
                        MergeMain::UpToDate => {}
                    }
                }
                let missing =
                    if idle && !crate::ports::git::named_saved_refs(&ticket.body).is_empty() {
                        self.git.fetch_named_saved(worktree, &ticket.body)?
                    } else {
                        Vec::new()
                    };
                let brief = if missing.is_empty() {
                    brief
                } else {
                    format!(
                        "{brief}\n\n## Saved work no longer on the remote\n\nThese named refs are gone: {}. Continue the build without them.\n",
                        missing.join(", ")
                    )
                };
                let (job, result) =
                    self.step_job(at, JobKind::Build, worktree, brief, Vec::new(), None)?;
                (job, result.log)
            }
        };
        // All attempts in this build share its recorded starting head.
        // Older jobs have no baseline and retain the old recovery rule.
        let baseline = build_baseline(self.store, ticket.id)?;
        let commit = match self.git.changed(worktree)? {
            true => {
                let message = format!("{}: {}", ticket.id, ticket.title);
                self.commit_job_work(ticket.id, job, worktree, &message)?
            }
            false => {
                let head = self.git.current_head(worktree)?;
                let unchanged = match baseline {
                    Some(start) => start == head,
                    None => !self.git.ahead_of_main(worktree)?,
                };
                if unchanged {
                    self.save_wip(ticket.id, job)?;
                    return Err(Halt::Park(ParkReport {
                        step,
                        reason: ParkReason::NothingBuilt,
                        seen: last_lines(&read_report(&log), NOTHING_BUILT_LINES),
                        logs: vec![log],
                    }));
                }
                head
            }
        };
        self.save_wip(ticket.id, job)?;
        // The result is of the node the job was sent for, which a restart on
        // a changed config does not change, whether the job was taken or
        // reattached to; a job from before it was recorded is of the node
        // the config names now.
        let node = self
            .store
            .job_producer(job)?
            .or_else(|| self.job_node(ticket, facts, step, Brief::Build));
        Ok(self.append(ticket.id, &Event::Built { job, commit, node })?)
    }

    /// Take dirty work only once, before any job after a check placement.
    pub(in crate::conductor::drive) fn commit_placed_author_work(
        &self,
        ticket: TicketId,
        facts: &Facts,
        worktree: &Worktree,
    ) -> Result<bool, Halt> {
        if facts.placed.as_deref() != Some("check") || facts.merge_repair.is_some() {
            return Ok(false);
        }
        let after = self.placed_after(ticket, facts)?;
        let jobs = self.store.jobs(ticket)?;
        let events = self.store.events(ticket)?;
        if events
            .iter()
            .rev()
            .take_while(|e| e.name != "ticket.placed")
            .any(|e| e.name == "worktree.moved")
            || jobs.iter().any(|job| job.id > after)
        {
            return Ok(false);
        }
        let Some(job) = jobs.iter().rev().find(|job| job.id <= after) else {
            return Ok(false);
        };
        if !matches!(job.kind, JobKind::Build | JobKind::Fix) || job.state.is_none() {
            return Ok(false);
        }
        let stopped = events
            .iter()
            .any(|e| e.name == "job.stopped" && e.payload["job"] == job.id.0);
        let completed = events.iter().any(|e| {
            matches!(
                e.name.as_str(),
                "build.done" | "fix.done" | "check.fixed" | "check.repaired" | "check.unchanged"
            ) && e.payload["job"] == job.id.0
        });
        let handoff_failed = self
            .store
            .handoff(job.id)?
            .is_some_and(|h| h.outcome != "done");
        if (job.state == Some(JobState::Failed) || stopped || handoff_failed || !completed)
            && self.git.changed(worktree)?
        {
            let commit =
                self.commit_job_work(ticket, job.id, worktree, "Save work before placed check")?;
            self.append(ticket, &Event::WorktreeMoved { commit })?;
            return Ok(true);
        }
        Ok(false)
    }
}
