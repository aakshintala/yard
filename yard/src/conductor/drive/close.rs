//! After a merge or a close: saving the worktree and stopping jobs; a failed job.

use super::*;
use crate::ports::github::reader::reading;

impl Conductor<'_> {
    /// Finish a merged ticket, or one asked to close with no merge, in
    /// sub-steps: close the PR (a close request only), post the resolution
    /// note, close the issue unless the repo's `close_issue` leaves it open,
    /// remove the worktree, delete the remote branch,
    /// then close the ticket. Each sub-step's event is appended
    /// after its work, so a pass that dies resumes at the first sub-step the
    /// record does not show. Posting the note is idempotent by its marker, so
    /// a pass that died between the post and its event posts nothing twice.
    /// An internal ticket, or one with no issue, publishes nothing.
    ///
    /// A close with no merge first saves the worktree as it stands, under
    /// `refs/yard/closed/<ticket>` on the remote, before anything is closed
    /// or removed, and saves it again on a retry while the worktree is there. When the save fails the ticket parks `job_failed` for the
    /// closer with git's error and nothing else happens: a second close runs
    /// it again, and an unpark ends the request (the ticket's step runs).
    pub(super) fn after_merge(&self, ticket: &Ticket, facts: &Facts) -> Result<(), Halt> {
        // Every job of the ticket still open is stopped and ended, a merge's
        // as well as a close's: a job a pass left running (a check started
        // just before the merge) would otherwise stay running and hold its
        // slot after the ticket closes (t-1221).
        self.stop_jobs(ticket, facts)?;
        let github = self.code_host.for_ticket(ticket.id);
        // The record names the PR once its open is recorded. A crash between
        // the open and that event leaves no number, so a close looks the lane
        // branch's PR up. A moved ticket's PR is on its own `branch`, which
        // exists before any claim: a close before the first claim has no
        // worktree on record and still closes that PR.
        let pr = match (
            facts.pr,
            &facts.worktree,
            &facts.close_reason,
            &ticket.branch,
        ) {
            (Some(pr), ..) => Some(pr),
            (None, Some(lane), Some(_), _) => github.find_pr(
                &ticket.repo,
                &pr_branch(ticket, lane),
                ticket.branch.is_none().then_some(ticket.created_at),
            )?,
            (None, None, Some(_), Some(branch)) => github.find_pr(&ticket.repo, branch, None)?,
            _ => None,
        };
        // A close request does not say whether its PR merged. GitHub does, and
        // a PR merged by hand makes the ticket merged, not abandoned. With no
        // close request and no `merge.done`, the PR read merged: by hand, or
        // by a pass that died before it recorded the merge.
        let _reading = reading("conductor::after_merge");
        let mut seen = match pr {
            Some(pr) if !facts.merged => Some(github.fetch_pr(&ticket.repo, pr)?),
            _ => None,
        };
        // The work is saved before the PR is closed or anything is removed,
        // and again on every try until the worktree is gone, so what a job
        // or a role left in it between two tries is in the ref. A PR merged
        // outside yardd has its work on main: nothing to save.
        let merged_by_hand = seen.as_ref().map(|seen| seen.state) == Some(PrState::Merged);
        if facts.close_reason.is_some()
            && !facts.merged
            && !merged_by_hand
            && !facts.worktree_removed
        {
            self.save_closed(ticket, facts)?;
        }
        if let (Some(_), Some(pr)) = (&facts.close_reason, pr)
            && seen.as_ref().map(|seen| seen.state) == Some(PrState::Open)
        {
            let marker = format!("<!-- yard:pr-closed {} -->", ticket.id);
            let note = closed_note(facts.close_reason.as_deref());
            github.close_pr(&ticket.repo, pr, &marker, &note)?;
            // A merge may have landed between the read and the close, and then
            // the close changed nothing. What GitHub says now is the state.
            seen = Some(github.fetch_pr(&ticket.repo, pr)?);
        }
        let pr_state = seen.as_ref().map(|seen| seen.state);
        // A merged PR the record has no `merge.done` for gets it now, before
        // the other sub-steps, so the ticket counts as merged in the spend
        // median and the note names the merge commit.
        let refolded;
        let facts = match (pr, seen) {
            (
                Some(pr),
                Some(PrSnapshot {
                    state: PrState::Merged,
                    merge_commit: Some(commit),
                    ..
                }),
            ) => {
                self.append(ticket.id, &Event::Merged { pr, commit })?;
                refolded = self.recorded_facts(ticket.id)?;
                &refolded
            }
            _ => facts,
        };
        let merged =
            facts.close_reason.is_none() || facts.merged || pr_state == Some(PrState::Merged);
        if let (Some(_), Some(pr)) = (&facts.close_reason, pr)
            && !merged
            && !facts.pr_closed
        {
            self.append(ticket.id, &Event::PrClosed { pr })?;
        }
        if let Some(issue) = ticket.github_issue.filter(|_| !ticket.internal) {
            if !facts.noted {
                let marker = format!("<!-- yard:resolution {} -->", ticket.id);
                let note = Self::resolution(facts, merged);
                github.post_resolution(&ticket.repo, issue, &marker, &note)?;
                self.append(ticket.id, &Event::ResolutionNoted { issue })?;
            }
            // The repo's `close_issue` may leave the issue open: the note
            // above says what yard did, and nothing is recorded, so the
            // sync neither closes the issue nor reads it as reopened.
            if !facts.issue_closed && self.settings().close_issue().closes(merged) {
                let how = match merged {
                    true => IssueClose::Completed,
                    false => IssueClose::NotPlanned,
                };
                github.close_issue(&ticket.repo, issue, how)?;
                self.append(ticket.id, &Event::IssueClosed { issue })?;
            }
        }
        // The record may not name the worktree: the claim step makes it before
        // it merges main, so a conflict or a crash leaves one with no
        // `claim.done`. The git port finds it by repo and ticket.
        self.remove_check_worktrees(ticket, facts)?;
        if !facts.worktree_removed {
            let Worktree { path, .. } = self.git.remove_worktree(&ticket.repo, ticket.id)?;
            self.append(ticket.id, &Event::WorktreeRemoved { path })?;
        }
        // Last, so the PR closed above can no longer reopen onto a deleted branch.
        // The branch's delete removes its wip ref too. A save in it that the
        // pushed head does not hold was never laid over for a job (parks.md
        // section 3): `after_merge.save_unused` records it before the delete,
        // so a retry after the ref is gone still has it, and Activity shows
        // it once; it asks nothing, so it is no post (console-api.md, What
        // `yardd` posts). A failed look is an error: the ref stays until a
        // retry reads it.
        if !facts.branch_deleted {
            if !facts.save_unused
                && let Some(save) =
                    self.git
                        .unused_save(&ticket.repo, ticket.id, facts.pushed.as_ref())?
            {
                let row = Event::SaveUnused {
                    commit: save.clone(),
                }
                .to_record()
                .map_err(StoreError::Json)?;
                self.store.append_held_all(self.held(ticket.id), &[row])?;
            }
            let imported = ticket.branch.as_deref();
            let branch = self.git.delete_branch(&ticket.repo, ticket.id, imported)?;
            self.append(ticket.id, &Event::BranchDeleted { branch })?;
        }
        // A held push's head yardd's clone kept is dropped with the ticket.
        let branch = match (&ticket.branch, &facts.worktree) {
            (Some(branch), _) => branch.clone(),
            (None, Some(lane)) => lane.branch.clone(),
            (None, None) => format!("yard/{}", ticket.id),
        };
        self.git.delete_parked(&ticket.repo, &branch, None)?;
        // A kept save is under the ticket's own branch, an imported ticket's too.
        if ticket.branch.is_some() {
            let own = format!("yard/{}", ticket.id);
            self.git.delete_parked(&ticket.repo, &own, None)?;
        }
        self.git
            .delete_parked(&ticket.repo, &closed_parked(ticket.id), None)?;
        // Closing, the event and the release are one transaction: a closed
        // ticket with no `after_merge.done` could never be claimed again to
        // finish.
        let event = |unblocked: &[TicketId]| {
            let unblocked = unblocked.to_vec();
            Event::AfterMerge { unblocked }.to_row()
        };
        // A close with no merge withdraws the questions to the owner still
        // waiting on the ticket; a merged ticket's stay, so its post-merge
        // checks survive (console-api.md, Kinds, `question`).
        let withdrawn = (!merged)
            .then(|| crate::store::withdrawn_line(ticket.id, facts.close_reason.as_deref()));
        self.store
            .finish_ticket(self.held(ticket.id), withdrawn.as_deref(), event)?;
        Ok(())
    }

    /// Save the closed ticket's worktree under its ref and record it; park
    /// for the closer when the commit or the push fails. A host that is down
    /// is a wait, as anywhere else.
    ///
    /// The push step's compare runs first, on the commit the save would push
    /// (parks.md section 3b): a workflow change is not pushed, and the ticket
    /// parks `workflow_edit` for that reason's taker, the close standing.
    /// Once an unpark released that park, the taker has pushed the change to
    /// the ref, and the save is pushed with no compare. A save GitHub refuses
    /// for want of `workflows` parks the same way, with its message.
    pub(super) fn save_closed(&self, ticket: &Ticket, facts: &Facts) -> Result<(), Halt> {
        let reference = crate::ports::git::closed_ref(ticket.id);
        let held = |commit: Option<CommitSha>, paths: Vec<String>, refusal: Option<&str>| {
            let commit = commit.unwrap_or_else(|| CommitSha("the worktree as it stands".into()));
            self.store
                .hold_close(self.held(ticket.id), &commit, &reference, &paths)?;
            // The commit goes to yardd's clone, so the taker pushes it from
            // there and never needs the lane's host (D-816-1).
            let name = closed_parked(ticket.id);
            let parked = crate::ports::git::parked_ref(&name);
            let kept = self.keep_head(ticket, &commit, &name)?;
            let kept = match &kept {
                Ok(clone) => Ok((clone.as_path(), parked.as_str())),
                Err(error) => Err(error.as_str()),
            };
            let mut report = ParkReport {
                step: Step::AfterMerge,
                reason: ParkReason::WorkflowEdit,
                seen: close_workflow_seen(ticket.id, &reference, &commit, &paths, refusal, kept),
                logs: Vec::new(),
            };
            let (name, payload) = self.parked_row(&mut report)?;
            self.store
                .append_held(self.held(ticket.id), &name, &payload)?;
            Err(Halt::Parked(report))
        };
        let compared = match self.git.closed_workflows(&ticket.repo, ticket.id) {
            Ok(compared) => compared,
            Err(error @ PortError::HostDown { .. }) => return Err(error.into()),
            Err(error) => return self.save_failed(ticket, facts, &reference, error),
        };
        let Some(compared) = compared else {
            return Ok(());
        };
        if !facts.close_save_released {
            let edits = super::super::workflow_edits(&compared.files);
            if !edits.paths.is_empty() {
                return held(Some(compared.commit), edits.paths, None);
            }
        }
        let error = match self.git.save_closed(&ticket.repo, ticket.id) {
            Ok(Some(commit)) => {
                self.append(ticket.id, &Event::CloseSaved { reference, commit })?;
                return Ok(());
            }
            Ok(None) => return Ok(()),
            Err(error @ PortError::HostDown { .. }) => return Err(error.into()),
            Err(error) => error,
        };
        if let PortError::Failed { message, .. } = &error
            && let Some(paths) = super::super::refused_for_workflows(message)
        {
            return held(Some(compared.commit), paths, Some(message));
        }
        self.save_failed(ticket, facts, &reference, error)
    }

    /// The close's save failed for a reason no role's push fixes: park
    /// `job_failed` for the closer with git's error.
    pub(super) fn save_failed(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        reference: &str,
        error: PortError,
    ) -> Result<(), Halt> {
        let mut report = ParkReport {
            step: Step::AfterMerge,
            reason: ParkReason::JobFailed,
            seen: format!(
                "the close could not save the worktree to {reference}, so nothing was closed \
                 or removed: {error}. another `yard ticket close` tries again; `yard unpark` drops the close"
            ),
            logs: Vec::new(),
        };
        let (name, mut payload) = self.parked_row(&mut report)?;
        if let (Some(closer), serde_json::Value::Object(map)) = (&facts.closed_by, &mut payload)
            && closer != crate::store::YARDD
        {
            map.insert("for".to_string(), serde_json::Value::String(closer.clone()));
        }
        self.store
            .append_held(self.held(ticket.id), &name, &payload)?;
        Err(Halt::Parked(report))
    }

    /// Stop every job of the ticket that has not ended and record it ended,
    /// before the abandon path removes anything. A close request drops the
    /// claim while a job may still run in the worktree. The pass lock keeps
    /// the old holder's pass on this host from running beside this one, so no
    /// job starts while these are stopped.
    ///
    /// Each stop is recorded as `job.stopped` with the reason `ticket closed`
    /// (`ticket merged` for a merge) and the worktree's head and uncommitted
    /// paths read before it; no report goes out, since the ticket is closing.
    pub(super) fn stop_jobs(&self, closing: &Ticket, facts: &Facts) -> Result<(), ConductorError> {
        let why = match facts.close_reason {
            Some(_) => CLOSE_STOP,
            None => MERGE_STOP,
        };
        self.stop_open(closing, facts, None, why)
    }

    /// Record that the merge call is under way (a merge hold set meanwhile
    /// is a wait), then stop each check job of the ticket still open: the
    /// merge is not made over a check that runs, and the call is the pass's
    /// last act, so no check starts after this. The record's write also
    /// writes any job end the pass held, so a job left open here is one no
    /// pass is waiting on (t-1221). `false`, with nothing begun, when a role
    /// placed the ticket since `facts` was read (t-1773), or the policy no
    /// longer permits the empty checks read by this pass. A review trust
    /// counter other than the pass read is recorded as a fence, and is a wait.
    #[inline(never)]
    pub(super) fn begin_merge(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        empty_checks: bool,
    ) -> Result<bool, Halt> {
        self.check_merge_hold(ticket.id)?;
        match self.store.begin_merge_if(
            self.held(ticket.id),
            facts.placements,
            facts.review_epoch,
            || !empty_checks || self.settings().no_ci(),
        ) {
            Ok(Some(MergeStop::TrustChanged { now })) => {
                self.record_fenced(Act::Merge, ticket.id, facts, now)?;
                return Err(Halt::Wait(Step::Merge, Wait::Fenced));
            }
            Ok(Some(MergeStop::PolicyChanged)) => return Ok(false),
            Ok(Some(MergeStop::Placed)) => return Ok(false),
            Ok(Some(MergeStop::Held(hold))) => {
                return Err(Halt::Wait(Step::Merge, merge_held(&hold)));
            }
            Ok(None) => {}
            Err(StoreError::Blocked { by, .. }) => {
                return Err(Halt::Wait(
                    Step::Merge,
                    Wait::Blockers(format!(
                        "waiting for {}",
                        by.iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(", ")
                    )),
                ));
            }
            Err(error) => return Err(ConductorError::Store(error).into()),
        }
        self.stop_open(ticket, facts, Some(JobKind::Check), MERGE_CHECK_STOP)?;
        Ok(true)
    }

    /// Stop and end each unfinished job of the ticket of `kind` (any kind
    /// for `None`), recording `why`. A job runs on the host its run is on:
    /// the stop, the read of its result and the release of its slot go through
    /// that host's runner, as a host check's own run does.
    #[inline(never)]
    fn stop_open(
        &self,
        closing: &Ticket,
        facts: &Facts,
        kind: Option<JobKind>,
        why: &str,
    ) -> Result<(), ConductorError> {
        let ticket = closing.id;
        let jobs: Vec<Job> = self
            .store
            .unfinished_jobs(ticket)?
            .into_iter()
            .filter(|job| kind.is_none_or(|kind| job.kind == kind))
            .collect();
        let state = match jobs.is_empty() {
            true => None,
            false => self.git.state(&closing.repo, ticket)?,
        };
        for job in jobs {
            // Recorded first: a pass that dies between the stop and the
            // record would leave a job that is no longer unfinished, and
            // nothing to retry the record from. One already recorded (by
            // `yard job stop`, or by a pass that died before the stop took)
            // is not recorded twice.
            if !facts.stopped.iter().any(|(stopped, _)| *stopped == job.id) {
                let stopped = Event::JobStopped {
                    job: job.id,
                    by: facts
                        .closed_by
                        .clone()
                        .unwrap_or_else(|| "yardd".to_string()),
                    why: Some(why.to_string()),
                    head: state.as_ref().map(|state| state.head.clone()),
                    uncommitted: state
                        .as_ref()
                        .map(|state| state.uncommitted.clone())
                        .unwrap_or_default(),
                };
                self.append(ticket, &stopped)?;
            }
            let (log, tokens, usage) = self.on_host_of(&job, |jobs| {
                jobs.stop(&job.key)?;
                let handle = match &job.handle {
                    Some(handle) => Some(JobHandle(handle.clone())),
                    None => jobs.find(&job.key)?,
                };
                Ok(match handle {
                    Some(handle) => {
                        let result = jobs.result(&handle)?;
                        (result.log, result.tokens, result.usage)
                    }
                    None => (String::new(), None, Usage::default()),
                })
            })?;
            self.store
                .finish_job_using(job.id, JobState::Failed, &log, tokens, &usage)?;
        }
        Ok(())
    }

    /// Run `act` with the job runner of the host `job`'s run is on: this
    /// pass's own for a job on its host, else the other host's through
    /// `others`, so its slot there is freed. A pass with no `others` reaches
    /// its own host only. An error when the host does not answer: the caller
    /// waits for it, and the job stays open for the next try.
    fn on_host_of<T>(
        &self,
        job: &Job,
        act: impl FnOnce(&dyn JobRunner) -> Result<T, PortError>,
    ) -> Result<T, ConductorError> {
        let host = match self.store.job_placed(job.id)? {
            Some((_, _, host)) if host != self.host => host,
            _ => return Ok(act(self.jobs)?),
        };
        let Some(others) = self.others else {
            return Ok(act(self.jobs)?);
        };
        let checks = self.settings().host_checks();
        let check = checks.iter().find(|check| check.host == host);
        let check = check.map_or("", |check| check.name.as_str());
        let mut act = Some(act);
        let mut done = None;
        others.on_host(&host, check, &mut |_, jobs| {
            done = act.take().map(|act| act(jobs));
        })?;
        match done {
            Some(done) => Ok(done?),
            None => Err(PortError::HostDown { host }.into()),
        }
    }

    /// The resolution note: what was done, and nothing else (descriptions.md,
    /// amendment 2). Decisions, console posts and the close reason stay in
    /// yard's store: the issue is public.
    pub(super) fn resolution(facts: &Facts, merged: bool) -> String {
        match (merged, facts.pr, &facts.merge_commit) {
            (false, _, _) => closed_note(facts.close_reason.as_deref()),
            (_, Some(pr), Some(commit)) => format!("Resolved by #{pr}, merged as {commit}."),
            (_, Some(pr), None) => format!("Resolved by #{pr}."),
            (_, None, _) => "Resolved.".to_string(),
        }
    }

    /// Run the step's job and record it. A job that fails parks the step.
    ///
    /// The job's row and key are recorded before the runner is asked to start
    /// it, and the handle after. An earlier pass that died partway left an
    /// unfinished job of this kind: this pass waits on that job instead of
    /// starting a second one in the same worktree, asking the runner for it by
    /// key when the handle was never recorded.
    pub(super) fn job(
        &self,
        step: Step,
        run: RunId,
        spec: &JobSpec,
        on: Option<&CommitSha>,
    ) -> Result<(JobId, JobResult), Halt> {
        match self.job_read(step, run, spec, on, None, None)? {
            Some(done) => Ok(done),
            None => Err(Halt::Superseded),
        }
    }

    /// [`Self::job`] for a review, as [`Self::run_job_read`] is: `None` when
    /// the ticket was placed since the pass read the `read` placements its
    /// order carries, so the next step reads the record again (t-1773).
    pub(super) fn job_read(
        &self,
        step: Step,
        run: RunId,
        spec: &JobSpec,
        on: Option<&CommitSha>,
        read: Option<u32>,
        member: Option<&Member>,
    ) -> Result<Option<(JobId, JobResult)>, Halt> {
        loop {
            let Some((job, state, result, retried)) =
                self.run_job_read(step, run, spec, on, true, read, member)?
            else {
                return Ok(None);
            };
            if state == JobState::Succeeded {
                return Ok(Some((job, result)));
            }
            if retried {
                continue;
            }
            return Err(self.job_failed(step, spec, job, result)?);
        }
    }

    /// The park for a `kind` job, `job`, that failed with `result` and is
    /// not retried. `Ok` is the park to return; `Err` is a read that failed.
    pub(super) fn job_failed(
        &self,
        step: Step,
        spec: &JobSpec,
        job: JobId,
        result: JobResult,
    ) -> Result<Halt, Halt> {
        let kind = spec.kind;
        let facts = self.recorded_facts(spec.ticket)?;
        let events = self.events_named(spec.ticket, &["job.retried"])?;
        // The job the retry under `rule` on this head started again.
        let first = |rule: &str| {
            events.iter().rev().find_map(|event| match event {
                Event::JobRetried {
                    job,
                    kind: k,
                    rule: r,
                    commit,
                    ..
                } if *k == kind && *commit == facts.head && r == rule => Some(*job),
                _ => None,
            })
        };
        let cut = result.cut;
        let context = self.context_seen(spec.ticket, kind, job, &result)?;
        let logs = park_logs(kind, &result);
        let retried = facts
            .retried
            .into_iter()
            .filter(|(k, c, rule)| {
                *k == kind
                    && *c == facts.head
                    && ![QUOTA, CONTEXT_FULL, GAVE_UP, "unfinished"].contains(&rule.as_str())
            })
            .map(|(_, _, rule)| rule)
            .collect::<Vec<_>>();
        // The retry that spent the shared budget (`no_result`, `cut` or
        // `no_verdict`), not an unrelated startup retry before it.
        let rule = retried
            .iter()
            .find(|rule| unfinished(rule))
            .or(retried.first());
        let both = |rule: &str| {
            let first =
                first(rule).map_or_else(|| "not recorded".to_string(), |job| job.0.to_string());
            format!(
                "(job {first}), retried once ({rule}), and the retry (job {})",
                job.0
            )
        };
        let seen = match rule {
            Some(rule) if rule == CUT => format!(
                "the {kind} job was cut short with no end recorded (a restart, a kill or \
                 a lost worker) {} {}",
                both(CUT),
                if cut {
                    "was cut short too"
                } else {
                    "failed too"
                }
            ),
            Some(rule) if rule == NO_VERDICT => format!(
                "the {kind} job failed with no verdict {} {}",
                both(NO_VERDICT),
                if cut {
                    "was cut short with no end recorded"
                } else {
                    "failed too"
                }
            ),
            Some(rule) if rule == NO_RESULT && cut => format!(
                "the {kind} job ended its turn with no result recorded {} was cut short \
                 with no end recorded (a restart, a kill or a lost worker)",
                both(NO_RESULT)
            ),
            Some(rule) if rule == NO_RESULT => format!(
                "the {kind} job ended its turn with no result recorded {} did not finish \
                 either",
                both(NO_RESULT)
            ),
            Some(rule) => format!(
                "the {kind} job failed, retried once after its first run never reached a \
                 model ({rule})"
            ),
            None => format!("the {kind} job failed"),
        };
        let seen = with_helper_error(context.unwrap_or(seen), &result);
        Ok(Halt::Park(ParkReport {
            step,
            reason: ParkReason::JobFailed,
            seen,
            logs,
        }))
    }
}

/// Keep a redacted helper connection failure alongside the park's context.
pub(super) fn with_helper_error(mut seen: String, result: &JobResult) -> String {
    if let Some(error) = result
        .usage
        .failure
        .as_deref()
        .and_then(|failure| failure.strip_prefix("helper connection: "))
    {
        seen.push_str(&format!(": {error}"));
    }
    seen
}
