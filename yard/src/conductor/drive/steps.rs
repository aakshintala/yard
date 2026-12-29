//! Each step's arm: build, check, rerun, merge of main, reviews, fix and verify.

use super::*;
use crate::config::ReviewFamily;

impl Conductor<'_> {
    /// [`Self::step`]'s `Diagnose` arm, in its own frame.
    pub(super) fn diagnose_step(&self, at: StepRun<'_>, brief: String) -> Result<(), Halt> {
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
    pub(super) fn build_step(&self, at: StepRun<'_>, brief: String) -> Result<(), Halt> {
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
            bug_ticket(ticket),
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
                let fresh = idle && build_baseline(&events).is_none();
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
                let (job, result) =
                    self.step_job(at, JobKind::Build, worktree, brief, Vec::new(), None)?;
                (job, result.log)
            }
        };
        // All attempts in this build share its recorded starting head.
        // Older jobs have no baseline and retain the old recovery rule.
        let baseline = build_baseline(&self.store.events(ticket.id)?);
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

    /// Recover a clean, saved multi-merge repair rejected by the old validator
    /// before a role's placement at check. Never replace work made since it.
    pub(super) fn recover_placed_merge(
        &self,
        ticket: TicketId,
        facts: &Facts,
        worktree: &Worktree,
        head: &CommitSha,
    ) -> Result<bool, ConductorError> {
        if facts.placed.as_deref() != Some("check")
            || facts.merge_repair.is_some()
            || self.git.changed(worktree)?
        {
            return Ok(false);
        }
        let events = self.store.events(ticket)?;
        let Some(placement) = events
            .iter()
            .rposition(|event| event.name == "ticket.placed")
        else {
            return Ok(false);
        };
        let jobs = self.store.jobs(ticket)?;
        let after = facts.placed_after.unwrap_or_else(|| {
            jobs.iter()
                .filter(|job| job.started_at <= events[placement].at)
                .map(|job| job.id)
                .max()
                .unwrap_or(JobId(0))
        });
        if jobs.iter().any(|job| job.id > after) {
            return Ok(false);
        }
        let Some(job) = jobs.iter().rev().find(|job| job.id <= after) else {
            return Ok(false);
        };
        if job.kind != JobKind::Fix || job.state != Some(JobState::Succeeded) {
            return Ok(false);
        }
        let Some(park) = events[..placement]
            .iter()
            .rposition(|event| event.name == "parked")
        else {
            return Ok(false);
        };
        let report = &events[park].payload;
        if report["reason"] != "merge_conflict"
            || !report["seen"]
                .as_str()
                .is_some_and(|seen| seen.contains("the repair made no merge commit"))
            || events[park + 1..placement]
                .iter()
                .any(|event| event.name != "unparked")
        {
            return Ok(false);
        }
        let Some(start) = events[..park]
            .iter()
            .rev()
            .find(|event| event.name == "merge.repair_started")
        else {
            return Ok(false);
        };
        let Some(main) = start.payload["main"].as_str() else {
            return Ok(false);
        };
        let Some(saved) = events[..park]
            .iter()
            .rev()
            .find(|event| event.name == WIP_SAVED && event.payload["after_job"] == job.id.0)
            .and_then(|event| event.payload["commit"].as_str())
        else {
            return Ok(false);
        };
        let saved = CommitSha(saved.to_string());
        let main = CommitSha(main.to_string());
        let Some((merge, _, true)) = self.repair_lineage(worktree, head, &main, &saved)? else {
            return Ok(false);
        };
        let current = self.git.current_head(worktree)?;
        if current != *head && current != saved {
            return Ok(false);
        }
        let first = self.merge_resolved(worktree, &merge)?;
        let (conflicted, differs, added, dropped) = match first {
            Some(Event::MergeResolved {
                conflicted,
                differs,
                added,
                dropped,
                ..
            }) => (conflicted, differs, added, dropped),
            _ => (Vec::new(), Vec::new(), 0, 0),
        };
        let resolved = Event::MergeResolved {
            commit: saved.clone(),
            conflicted,
            differs,
            added,
            dropped,
            full: Some(super::super::measure::Full::MultipleMerges),
            merge_commit: Some(merge.clone()),
            follow_ups: self.git.follow_up(worktree, &merge, &saved)?.commits,
        };
        let files: Vec<String> = start.payload["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|file| file.as_str().map(str::to_owned))
            .collect();
        self.git.reset_keep(worktree, &saved)?;
        if !self.git.conflict_markers(worktree, &files)?.is_empty() {
            self.git.reset_keep(worktree, head)?;
            return Ok(false);
        }
        // A moved head invalidates earlier reviews. Full reviews cover every
        // repair resolution, including merges the old park could not record.
        self.append_merge_resolved(
            ticket,
            Event::WorktreeMoved { commit: saved },
            Some(resolved),
            Vec::new(),
            None,
        )?;
        Ok(true)
    }

    /// Take dirty work only once, before any job after a check placement.
    pub(super) fn commit_placed_author_work(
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

    /// [`Self::step`]'s `Check` arm, in its own frame (t-470).
    pub(super) fn check_step(&self, at: StepRun<'_>, brief: String) -> Result<(), Halt> {
        let StepRun {
            step,
            ticket,
            run,
            facts,
            authors,
            ..
        } = at;
        let worktree = need(&facts.worktree, "a worktree")?;
        // An imported ticket placed at a check may have no build or fix on
        // record. Capture its actual branch head before dispatching the check.
        if facts.head.is_none() {
            if self.commit_placed_author_work(ticket.id, facts, worktree)? {
                return Ok(());
            }
            let commit = self.git.current_head(worktree)?;
            self.append(ticket.id, &Event::WorktreeMoved { commit })?;
            return Ok(());
        }
        let commit = need(&facts.head, "a commit")?;
        // The diagnosis named a host whose local check proves the fix: a
        // check anywhere else proves nothing, so a mark a role changed or
        // cleared since, or a pass running on another host, parks the
        // ticket for a ruling on its proof.
        // A member's job already runs once this is called for its end.
        let resumed = at.member.is_some_and(Member::has_job);
        if let Some(host) = &facts.proof_host
            && !resumed
        {
            let marked = self.store.ticket(ticket.id)?.host_mark;
            if marked.as_deref() != Some(host.as_str()) || self.host != *host {
                return Err(Halt::Park(ParkReport {
                    step,
                    reason: ParkReason::NoCiJob,
                    seen: format!(
                        "the diagnosis proves the fix by the local check on host {host}, and \
                         the ticket is {} while this pass runs on host {}",
                        match &marked {
                            Some(mark) => format!("marked host:{mark}"),
                            None => "not marked for any host".to_string(),
                        },
                        self.host
                    ),
                    logs: Vec::new(),
                }));
            }
        }
        // The repair ended blocked on a red main: wait for main, then
        // merge it in, which the check runs on, or first the repair a
        // placement still asks for (t-1534).
        if facts.check_failed.is_none() && facts.check_main_red.as_ref() == Some(commit) {
            // Only a main that is not red ends the wait: one still
            // running its checks has not shown the failure gone, and
            // one whose failed checks are all outside `main_checks`
            // is not red (repos.md section 4).
            if let Some(what) = self.main_red_wait(ticket, facts)? {
                return Err(Halt::Wait(step, Wait::MainRed(what)));
            }
            if self.merge_main_before_rerun(
                ticket.id,
                step,
                worktree,
                commit,
                Vec::new(),
                Vec::new(),
            )? {
                return Ok(());
            }
        }
        // A placement at a repair node: its repair runs next, whether the
        // head's check passed (t-1037) or has no result (t-1534).
        let shape = self.shape(ticket);
        let placed = (facts.check_failed.is_none()
            && shape
                .pipeline
                .placed_job_decision(shape, facts, step)
                .is_some())
        .then(|| {
            let checked = facts.checked.as_ref() == Some(commit);
            placed_repair(commit, checked, facts.last_check_failed.as_ref())
        });
        let brief = match placed.is_some() && facts.checked.as_ref() != Some(commit) {
            true => unchecked_head(commit, facts.last_check_failed.as_ref(), brief),
            false => brief,
        };
        // The head's job is sent back to repair a failed check.
        if let Some(failure) = facts.check_failed.as_ref().or(placed.as_ref()) {
            let authors = authors.to_vec();
            return self.repair(
                ticket,
                run,
                facts,
                worktree,
                failure,
                brief,
                authors.to_vec(),
            );
        }
        // A merge of main a pass made and died before recording is
        // recorded as such, so it keeps its repair grant.
        // For a group both are done before any member starts
        // (`run_group`): a review may be running in the worktree by now.
        if at.member.is_none()
            && (self.unrecorded_head(ticket.id, worktree, commit)?
                || self.commit_placed_author_work(ticket.id, facts, worktree)?)
        {
            return Ok(());
        }
        let commit = commit.clone();
        // A check job a dead pass left running is reattached to, not
        // answered by a receipt: it may be running yet. Its command
        // and `check_env` are the ones it started under, which this
        // pass cannot read back, so its pass is never receipted. A
        // worktree with uncommitted changes is not the tree the
        // receipt names: it is checked as it is, and receipts nothing.
        let receipt = match self.store.unfinished_job(ticket.id, JobKind::Check)? {
            _ if resumed => None,
            Some(_) => None,
            // A check after an unchanged repair or `--recheck` is
            // asked for fresh: no receipt answers it.
            None if facts.repair_unchanged.is_some() || facts.recheck => None,
            // The check that lost its lane token is run again as a new job
            // (D-497-1): a receipt another ticket wrote meanwhile would
            // answer it with no job, no token and no base run.
            None if facts.token_lost.contains(&commit) => None,
            None => self.receipt_key(ticket, worktree, &commit, None)?,
        };
        let receipt = match receipt {
            Some(_) if self.git.changed(worktree)? => None,
            receipt => receipt,
        };
        if let Some(key) = &receipt
            && let Some(job) = self.store.receipt(key, self.receipt_window())?
        {
            let receipt = Some(job);
            let event = Event::Checked {
                job,
                commit,
                receipt,
            };
            return Ok(self.append(ticket.id, &event)?);
        }
        let spec = JobSpec {
            edit: false,
            models: None,
            command: None,
            quota: Default::default(),
            not_harness: Vec::new(),
            head: None,
            builds: None,
            token: None,
            ticket: ticket.id,
            ticket_kind: ticket.kind,
            kind: JobKind::Check,
            worktree: worktree.path.clone(),
            brief,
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
            lane: Default::default(),
            token_limit: None,
            slot: None,
            build_only: false,
            failed_first: facts.failed_last.clone(),
            compare_base: self.shape(ticket).pipeline.groups_check(),
        };
        if let Some(member) = at.member
            && !resumed
        {
            *member.receipt.borrow_mut() = receipt.clone();
        }
        let ran = self.run_job_read(step, run, &spec, Some(&commit), false, None, at.member)?;
        let Some((job, state, result, _)) = ran else {
            return Err(Halt::Error(ConductorError::Missing("a job to run")));
        };
        let receipt = match at.member {
            Some(member) => member.receipt.take(),
            None => receipt,
        };
        // A commit made while the check ran was not checked.
        // While a review still runs there the worktree is not read: the push
        // looks at it again.
        if !(at.member.is_some() && self.others_review(ticket.id, job)?)
            && self.worktree_moved(ticket.id, worktree, &commit)?
        {
            return Ok(());
        }
        if state == JobState::Failed {
            return self.check_ended(ticket, facts, job, commit, result);
        }
        // A check that changes a file, as one that rewrites a lock
        // file, leaves no receipt: what it passed is not the tree.
        let receipt = match receipt {
            Some(key) if !self.git.changed(worktree)? => Some(key),
            _ => None,
        };
        // A check that failed and passed its rerun passed: what
        // failed is recorded as flaky with it (contracts.md). Its
        // receipt follows the record, never comes before it: a pass
        // that died between the two would find the receipt, and
        // pass the check with its sightings lost.
        let flakes = Self::local_flakes(ticket, state, &result);
        // The repo's `flake = fail`: the pass on rerun fails the check.
        if !flakes.is_empty() && self.settings().flake() == FlakePolicy::Fail {
            return self.rerun_pass_failed(ticket, facts, job, commit, result);
        }
        let event = Event::Checked {
            job,
            commit: commit.clone(),
            receipt: None,
        };
        if !flakes.is_empty() {
            self.flakes_seen(ticket, &commit, &flakes, Seen::Local(job), Some(event))?;
            if let Some(key) = receipt {
                self.store.write_receipt(&key, job)?;
            }
            return Ok(());
        }
        if let Some(key) = receipt {
            self.store.write_receipt(&key, job)?;
        }
        Ok(self.append(ticket.id, &event)?)
    }

    /// [`Self::step`]'s `RerunCi` arm, in its own frame (t-470).
    pub(super) fn rerun_ci_step(&self, at: StepRun<'_>) -> Result<(), Halt> {
        let StepRun {
            step,
            ticket,
            facts,
            pr,
            ..
        } = at;
        let worktree = need(&facts.worktree, "a worktree")?;
        // Another PR may have landed the change since the push (t-1125).
        if self.close_if_on_main(ticket.id, worktree)? {
            return Ok(());
        }
        // A head the record does not give comes first: a merge a pass
        // made and died before recording, or a commit by hand.
        if self.unrecorded_head(ticket.id, worktree, need(&facts.head, "a commit")?)? {
            return Ok(());
        }
        // On a red main, a head that fails only what fails on main
        // waits for main, with no rerun, fix or park: once main is
        // green the merge below takes its fix in and CI runs again.
        // The ticket marked to fix main is not held by its own red.
        // A repo with `ci_verdict` has no such wait: its verdict already
        // forgave what fails on main, test by test.
        if !ticket.fixes_main
            && self.settings().ci_verdict().is_none()
            && let Some(PrRead::Ready(snapshot)) = pr
        {
            let failed: Vec<&str> = snapshot
                .checks
                .iter()
                .filter(|check| check.state == CheckState::Failed)
                .map(|check| check.name.as_str())
                .collect();
            if !failed.is_empty() {
                let step = next_step(self.shape(ticket), facts);
                let (red, running) = self.main_read(ticket)?;
                if let Some(red) = red
                    && red.covers(&failed)
                {
                    self.ci_ended_on_red_main(ticket, facts, pr)?;
                    return Err(Halt::Wait(step, Wait::MainRed(red.what())));
                }
                // A newer main commit still running its push run lists no
                // failed check yet: the head is compared with main's newest
                // red commit, as order.md section 4 says.
                if running {
                    match self.newest_red_main(ticket)? {
                        Some(red) if red.covers(&failed) => {
                            self.ci_ended_on_red_main(ticket, facts, pr)?;
                            return Err(Halt::Wait(step, Wait::MainRed(red.what())));
                        }
                        // A red that does not cover what failed: the
                        // head's own failure.
                        Some(_) => {}
                        // No red commit to compare with (the adapter cannot
                        // list main's commits): a head that already waits on
                        // the red holds `main:<repo>` until main reads
                        // green, so it keeps waiting.
                        None => {
                            let waiting = format!("main:{}", ticket.repo);
                            if self.store.conditions_held(ticket.id)?.contains(&waiting) {
                                self.ci_ended_on_red_main(ticket, facts, pr)?;
                                let what = "the checks still running on main".to_string();
                                return Err(Halt::Wait(step, Wait::MainRed(what)));
                            }
                        }
                    }
                }
            }
        }
        // A head wait_ci made by merging main onto a failed head that fails
        // again on one of the same tests: the merge and rerun were tried once
        // for this failure, so it goes to the fix, with no second merge of
        // main and no rerun (t-1104).
        let (failures, fix_first, build_failed) = self.ci_failures(ticket, facts, pr, None)?;
        // A stale quarantine entry is the branch's own to rename or delete:
        // no merge of main or rerun changes it, so it goes to the fix
        // (t-1252). The same for what `fix_first_pattern` names (t-1770).
        let stale: Vec<&str> = failures
            .iter()
            .map(String::as_str)
            .filter(|failure| crate::conductor::verdict::is_stale_quarantine(failure))
            .collect();
        let mut why: Vec<String> = Vec::new();
        if !stale.is_empty() {
            why.push(format!(
                "CI failed on {}: each names no test, so rename it to the test's new full \
                 name or delete it; main is not merged or CI rerun for it",
                stale.join(", ")
            ));
        }
        if !fix_first.is_empty() {
            why.push(format!(
                "CI failed on {}: only a change to the branch clears it; main is not merged \
                 or CI rerun for it",
                fix_first.join(", ")
            ));
        }
        if !why.is_empty() {
            let seen = why.join("; ");
            if self.ci_failed(ticket, facts, pr)? {
                return Ok(());
            }
            return self.ci_fix_or_park(ticket, facts, pr, seen, None);
        }
        let flake_failures: Vec<String> = failures
            .iter()
            .filter(|failure| !build_failed.contains(failure))
            .cloned()
            .collect();
        let mut lacks = self.lacks_fix(
            ticket,
            need(&facts.pushed, "a pushed commit")?,
            &flake_failures,
        )?;
        // A gate's failure or a cancelled run's is no sighting here either
        // (D-2569-1).
        if !lacks.is_empty() {
            let pushed = need(&facts.pushed, "a pushed commit")?;
            let sightable = self.sightable(ticket, pushed, &flake_failures)?;
            lacks = self.lacks_fix(ticket, pushed, &sightable)?;
        }
        if !lacks.is_empty() {
            self.store.reopen_failed_flakes_with_lacks(
                ticket.id,
                &lacks,
                need(&facts.pushed, "a pushed commit")?,
                &lacks,
                &[],
            )?;
        }
        if lacks.is_empty()
            && let Some((before, both)) = ci_repeat::repeated(facts, &failures)
        {
            let short = |commit: &CommitSha| commit.0.chars().take(7).collect::<String>();
            let seen = format!(
                "CI failed again on {} on {}, as on {} before main was merged in; \
                 main is not merged or CI rerun again for a repeat",
                both.join(", "),
                short(need(&facts.pushed, "a pushed commit")?),
                short(before),
            );
            if self.ci_failed(ticket, facts, pr)? {
                return Ok(());
            }
            return self.ci_fix_or_park(ticket, facts, pr, seen, None);
        }
        let head = need(&facts.head, "a commit")?;
        let carry = !failures.is_empty() && self.ci_covers_merge(facts, head, true);
        let failures = (failures, Vec::new());
        if self.merge_main_recording(ticket.id, step, worktree, head, failures, None, carry)? {
            return Ok(());
        }
        // Main is in the branch: a check no rerun can help goes to its
        // `fix_ci` job, else to yardd's own CI fix round, or parks
        // (repos.md section 2).
        if let Some(PrRead::Ready(snapshot)) = pr
            && let (Some(seen), _, _) = failed_checks(facts, &snapshot.checks)
        {
            self.note_cache_suspect(ticket, facts, pr)?;
            if self.ci_failed(ticket, facts, pr)? {
                return Ok(());
            }
            return self.ci_fix_or_park(ticket, facts, pr, seen, None);
        }
        // A repo that turned reruns off sends a failed check to the fix
        // round with no rerun (repos.md section 2).
        if !self.settings().rerun_failed_checks() {
            let seen = format!(
                "failed checks, not rerun (rerun_failed_checks is off): {}",
                failed_names(pr).join(", ")
            );
            self.note_cache_suspect(ticket, facts, pr)?;
            if self.ci_failed(ticket, facts, pr)? {
                return Ok(());
            }
            return self.ci_fix_or_park(ticket, facts, pr, seen, None);
        }
        let commit = need(&facts.pushed, "a pushed commit")?.clone();
        let github = self.code_host.for_ticket(ticket.id);
        if let Some(cache) = github.main_run_cache() {
            cache.forget(&ticket.repo, &commit.0);
        }
        let answer = github.rerun_failed(&ticket.repo, &commit);
        if let Some(cache) = github.main_run_cache() {
            cache.forget(&ticket.repo, &commit.0);
        }
        match answer? {
            Rerun::Requested { runs, tests } => {
                let event = Event::RerunRequested {
                    commit,
                    tests,
                    checks: failed_names(pr).into_iter().map(String::from).collect(),
                    runs,
                };
                self.append(ticket.id, &event)?;
                // GitHub can show the old failed checks just after a
                // rerun is asked for, so read the PR again later.
                Err(Halt::Wait(Step::WaitCi, Wait::Rerun))
            }
            Rerun::NotYet => Err(Halt::Wait(Step::WaitCi, Wait::FailedRunNotDone)),
            // The rerun is only a flake filter: its refusal says nothing
            // of the change, so the fix round goes on as after a failed
            // rerun (D-847-1).
            Rerun::Refused(reason) => {
                let seen = format!(
                    "CI failed on {}; {RERUN_REFUSED}: {reason}",
                    failed_names(pr).join(", ")
                );
                self.note_cache_suspect(ticket, facts, pr)?;
                if self.ci_failed(ticket, facts, pr)? {
                    return Ok(());
                }
                self.ci_fix_or_park(ticket, facts, pr, seen, Some(reason))
            }
        }
    }

    /// A CI failure that stood after the rerun, the merge of main and its
    /// repair: on a pipeline whose `wait_ci` `fail` leads to a `fix_ci`
    /// job, record `wait_ci.failed` with the failed checks main's own red
    /// does not name, and say so; the next pass starts the job
    /// (ci-throughput.md, section 3). `false`: the caller parks as before.
    /// On a pipeline with no such edge the failed tests are still recorded
    /// (`ci.tests_failed`) for the failure groups, and a closed flake ticket
    /// of one reopens.
    fn ci_failed(&self, ticket: &Ticket, facts: &Facts, pr: Option<&PrRead>) -> Result<bool, Halt> {
        let fixes_ci = self.shape(ticket).pipeline.fixes_ci();
        let commit = need(&facts.pushed, "a pushed commit")?.clone();
        let failed = failed_names(pr);
        // A repo with `ci_verdict` has had each test judged against main's
        // failures already: its unforgiven tests are the new failures, and
        // a failed check stays one, whatever main's own red names.
        let verdict = self.settings().ci_verdict().is_some();
        let (new, jobs, mut build_failed) = match verdict {
            true => self
                .last_verdict(ticket.id, &commit)?
                .map(|posted| {
                    let excluded: Vec<String> = posted
                        .new
                        .iter()
                        .filter(|entry| {
                            let bare = entry
                                .strip_suffix(crate::conductor::verdict::FIXES_MAIN_TARGET)
                                .unwrap_or(entry);
                            posted
                                .failures
                                .build_failed
                                .iter()
                                .any(|test| test.to_string() == bare)
                        })
                        .cloned()
                        .collect();
                    (posted.new, posted.failures.other, excluded)
                })
                .unwrap_or_default(),
            false => Default::default(),
        };
        // The ticket marked to fix main fixes main's failures too.
        let red = match ticket.fixes_main || verdict {
            true => None,
            false => self.main_read(ticket)?.0,
        };
        // What `fix_first_pattern` matches needs a change to the branch,
        // though main fails a check of that name (t-1770).
        let ours = match red {
            Some(_) => self.fix_first_checks(ticket, facts, pr)?,
            None => Vec::new(),
        };
        let mut checks: Vec<String> = Vec::new();
        for name in failed {
            let mains = red.as_ref().is_some_and(|red| {
                red.failed.iter().any(|known| known == name) && !ours.iter().any(|own| own == name)
            });
            if !mains && !checks.iter().any(|known| known == name) {
                checks.push(name.to_string());
            }
        }
        let on_main: Vec<String> = failed_names(pr)
            .into_iter()
            .filter(|name| !checks.iter().any(|check| check == name))
            .map(str::to_string)
            .collect();
        if !checks.is_empty() || !on_main.is_empty() {
            self.ci_end(ticket, facts, pr, checks.clone(), on_main)?;
        }
        // Every failure is main's own: the red main waits, not a fix.
        if checks.is_empty() {
            return Ok(false);
        }
        let rerun_failed = facts.flake_rerun.as_ref() == Some(&commit);
        // The failure groups need each failed test (t-1213); a repo with
        // `ci_verdict` has them in `new`.
        let tests = match verdict {
            true => Vec::new(),
            false => {
                let (tests, _, excluded) = self.ci_failures(ticket, facts, pr, Some(&checks))?;
                build_failed.extend(excluded);
                tests
            }
        };
        // A test whose flake ticket is closed has failed again, its rerun
        // included: that ticket opens again, not a new one.
        let failed: Vec<String> = new
            .iter()
            .chain(&tests)
            .filter(|test| !build_failed.contains(test))
            .cloned()
            .collect();
        let lacks = self.lacks_fix(ticket, &commit, &failed)?;
        // A branch's own repeated failure is only noted there (D-1520-1).
        let excepted = self.excepted_failures(ticket, facts, &commit, &lacks)?;
        // A gate's failure and a cancelled run's reopen no flake ticket.
        let flaked = self.sightable(ticket, &commit, &failed)?;
        self.store
            .reopen_failed_flakes_with_lacks(ticket.id, &flaked, &commit, &lacks, &excepted)?;
        // No `fix_ci` job to start: the failure is recorded for the failure
        // groups only, and the caller parks or fixes as before.
        if !fixes_ci {
            self.store
                .note_failed_tests(ticket.id, &commit.0, &failed, &jobs)?;
            return Ok(false);
        }
        self.append(
            ticket.id,
            &Event::CiFailed {
                commit,
                checks,
                rerun_failed,
                new,
                jobs,
                build_failed,
                tests,
            },
        )?;
        Ok(true)
    }

    /// A head that fails only what main fails has ended, as a pass, once no
    /// check is still pending.
    fn ci_ended_on_red_main(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        pr: Option<&PrRead>,
    ) -> Result<(), ConductorError> {
        if let Some(PrRead::Ready(snapshot)) = pr
            && snapshot
                .checks
                .iter()
                .all(|check| check.state != CheckState::Pending)
        {
            let on_main = failed_names(pr).into_iter().map(str::to_string).collect();
            self.ci_end(ticket, facts, pr, Vec::new(), on_main)?;
        }
        Ok(())
    }

    /// [`Self::step`]'s `MergeMain` arm, in its own frame (t-470).
    pub(super) fn merge_main_step(&self, at: StepRun<'_>, brief: String) -> Result<(), Halt> {
        let StepRun {
            step,
            ticket,
            run,
            facts,
            pr,
            authors,
            ..
        } = at;
        let worktree = need(&facts.worktree, "a worktree")?;
        if let Some(pending) = &facts.merge_repair {
            return self.repair_merge(
                ticket,
                run,
                facts,
                worktree,
                pending,
                brief,
                authors.to_vec(),
            );
        }
        // A pass that died after the merge commit and before its
        // event, or a role that resolved a conflict by hand, left the
        // worktree ahead of the record: a merge of main is recorded
        // now and the pass goes on. Any other new head is a commit by
        // hand, which the reviews must see. Main is merged only onto
        // the recorded head, so no merge hides such a commit.
        let head = self.git.current_head(worktree)?;
        let recorded = need(&facts.head, "a commit")?;
        if recorded != &head {
            match self.git.is_main_merge(worktree, &head, recorded)? {
                true => {
                    let event = Event::MainMerged {
                        commit: head.clone(),
                        carried: false,
                    };
                    self.append_merge(ticket.id, worktree, event, &head)?;
                }
                false => self.append(ticket.id, &Event::WorktreeMoved { commit: head })?,
            }
            return Ok(());
        }
        // A branch behind main after a refused merge, not a conflict:
        // GitHub's refusals bound these merges, and a read of
        // `behind` that is stale is a refused merge to try again, not
        // a conflict (#172).
        let behind = matches!(pr, Some(PrRead::Ready(read)) if read.behind && !read.conflicting());
        self.settle_overlap(ticket.id)?;
        let seen = match self.git.merge_main(worktree)? {
            MergeMain::Merged(commit) => {
                // CI failing on the pushed head, or its failed jobs rerun
                // with no pass since, is a merge after a CI failure.
                let ci_failed = matches!(pr, Some(PrRead::Ready(read))
                    if read.checks.iter().any(|check| check.state == CheckState::Failed))
                    || facts.ci_failed_on(facts.pushed.as_ref())
                    || (facts.rerun == facts.pushed && facts.ci_passed != facts.pushed);
                let carry = self.ci_covers_merge(facts, recorded, ci_failed);
                self.append_new_merge(ticket.id, worktree, recorded, &commit, |head| {
                    Event::MainMerged {
                        carried: carry && head == commit,
                        commit: head,
                    }
                })?;
                return Ok(());
            }
            MergeMain::Conflict { main, paths } => {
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
            // The ruling's merge of main found main already in the
            // branch: nothing to merge or repair there. A check that
            // failed on this head goes to its repair, with the ruling
            // in its brief; any other head, one the check passed on
            // included, runs the check first, and a failure then goes
            // to the repair. The ruling never parks again here
            // (D-239-2, D-239-4, D-244-1).
            MergeMain::UpToDate if facts.merge_owed => {
                if let Some(failure) = &facts.owed_failure {
                    let authors = authors.to_vec();
                    return self.repair(
                        ticket,
                        run,
                        facts,
                        worktree,
                        failure,
                        brief,
                        authors.to_vec(),
                    );
                }
                return self.step(Step::Check, ticket, run, facts, pr);
            }
            MergeMain::UpToDate if behind => {
                return self.step(Step::Merge, ticket, run, facts, pr);
            }
            // The ruling's check passed on this head: its answer is
            // given, and GitHub's conflict read is waited on, not
            // parked on a second time (D-244-1).
            MergeMain::UpToDate if facts.ruled_check.as_ref() == Some(recorded) => {
                return Err(Halt::Wait(
                    next_step(self.shape(ticket), facts),
                    Wait::StaleConflict,
                ));
            }
            MergeMain::UpToDate => {
                // GitHub's view of main is ahead of the fetch, or its
                // answer is stale: merging again would loop in this pass.
                "GitHub reports the pull request conflicts with main, and main is \
                 already merged into the branch"
                    .to_string()
            }
        };
        // The step that read the conflict: the CI wait or the merge.
        Err(Halt::Park(ParkReport {
            step: next_step(self.shape(ticket), facts),
            reason: ParkReason::MergeConflict,
            seen,
            logs: Vec::new(),
        }))
    }

    /// [`Self::step`]'s `Review` arm, in its own frame (t-470).
    pub(super) fn review_step(&self, at: StepRun<'_>, brief: String) -> Result<(), Halt> {
        let StepRun {
            step,
            ticket,
            run,
            facts,
            authors,
            ..
        } = at;
        let worktree = need(&facts.worktree, "a worktree")?;
        let commit = need(&facts.head, "a commit")?.clone();
        let mut brief = format!("{brief}\n\n{}", self.author_claims(ticket)?);
        // A review of a red main's fix is told so, with main's failing
        // checks, and marks what says the change leaves main red (order.md,
        // Amendment 2026-12-12).
        let asked = match self.fixing_red_main(ticket)? {
            Some(red) => {
                brief.push_str(&format!("\n\n{}", red_main_review(&ticket.repo, &red)));
                true
            }
            None => false,
        };
        // The code review, then the behaviour review: one per pass
        // of the loop, each recorded with its findings.
        // Then the review of a merge of main's resolution, when one
        // is due.
        let due = if let Some(member) = at.member
            && let Some(kind) = member.review
            && !self.shape(ticket).pipeline.has_read(&member.node, facts)
        {
            Some((kind, member.node.clone()))
        } else {
            let shape = self.shape(ticket);
            shape.pipeline.review_due(shape, facts).map(|node| {
                let kind = match node.kind {
                    crate::conductor::pipeline::NodeType::Review(kind) => kind,
                    _ => ReviewKind::Code,
                };
                (kind, node.name.clone())
            })
        };
        let (kind, review_node) = match due {
            Some((kind, name)) => (kind, name),
            None if !facts.resolution.is_empty() => (
                ReviewKind::Merge,
                self.shape(ticket)
                    .pipeline
                    .review_node(ReviewKind::Merge)
                    .to_string(),
            ),
            None if facts.second_review_runs()
                && !self.shape(ticket).pipeline.has_read(SECOND_REVIEW, facts) =>
            {
                brief.push_str(&self.placed_review(
                    ticket,
                    facts,
                    SECOND_REVIEW,
                    JobKind::Review,
                    None,
                )?);
                return self.second_review_step(at, brief, asked);
            }
            None => return Err(Halt::Error(ConductorError::Missing("a review to run"))),
        };
        let job_kind = match kind {
            ReviewKind::Behaviour => JobKind::Behaviour,
            _ => JobKind::Review,
        };
        if kind != ReviewKind::Merge {
            let member = at.member.map(|member| member.node.as_str());
            brief.push_str(&self.placed_review(ticket, facts, &review_node, job_kind, member)?);
        }
        // A review left behind by a pass that died is the review of
        // the commit it started on: on another head it is discarded,
        // so a head adopted since is never merged on an old review.
        // Only an order that carries every placement may start a job: one
        // made since `facts` was read sends the step back to the record.
        let ran = match &facts.resolution[..] {
            resolutions if !resolutions.is_empty() && kind == ReviewKind::Merge => {
                // Every merge of main still unread goes in: a second
                // merge never hides the resolution of the first.
                let mut sections = Vec::new();
                for resolved in resolutions {
                    let merge = resolved.merge_commit.as_ref().unwrap_or(&resolved.commit);
                    let resolution = self.git.resolution(worktree, merge)?.unwrap_or_default();
                    // The job's commits after its merge (t-802): their diff
                    // follows the resolution, so nothing goes unread.
                    let follow_up = match &resolved.merge_commit {
                        Some(merge) => {
                            Some(self.git.follow_up(worktree, merge, &resolved.commit)?)
                        }
                        None => None,
                    };
                    sections.push(resolution_section(
                        ticket,
                        resolved,
                        &resolution,
                        follow_up.as_ref().map(|follow_up| follow_up.diff.as_str()),
                    ));
                }
                let spec = JobSpec {
                    edit: false,
                    models: None,
                    command: None,
                    quota: Default::default(),
                    not_harness: Vec::new(),
                    head: None,
                    builds: None,
                    token: None,
                    ticket: ticket.id,
                    ticket_kind: ticket.kind,
                    kind: JobKind::Review,
                    worktree: worktree.path.clone(),
                    brief,
                    revision: ticket.revision,
                    findings: Vec::new(),
                    authors: authors.to_vec(),
                    family_preference: None,
                    builder: None,
                    tier: self.tier(ticket.id, step, JobKind::Review)?,
                    repair: None,
                    check_log: None,
                    conflict: None,
                    merge_review: Some(sections.join("\n\n")),
                    activation: None,
                    docs: String::new(),
                    lane: Default::default(),
                    token_limit: None,
                    slot: None,
                    build_only: false,
                    failed_first: Vec::new(),
                    compare_base: false,
                };
                self.job_read(
                    step,
                    run,
                    &spec,
                    Some(&commit),
                    Some(facts.placements),
                    at.member,
                )?
            }
            _ => {
                let spec = self.step_spec(at, job_kind, worktree, brief, Vec::new())?;
                self.job_read(
                    step,
                    run,
                    &spec,
                    Some(&commit),
                    Some(facts.placements),
                    at.member,
                )?
            }
        };
        let Some((job, result)) = ran else {
            return Ok(());
        };
        let JobOutput::Review {
            findings,
            blocks_main,
            notes,
        } = result.output
        else {
            return Err(unusable(step, job_kind, result));
        };
        // The findings and `review.done` go in together, so the record
        // never shows a review without the findings that block it.
        let causes = findings.iter().map(|(_, cause)| *cause).collect();
        let event = |review, findings: &[FindingId]| {
            let (commit, findings) = (commit.clone(), findings.to_vec());
            Event::Reviewed {
                job,
                review,
                commit,
                findings,
                kind,
                causes,
                node: Some(review_node.clone()),
            }
            .to_record()
        };
        let by = self.recorded_by(job, job_kind)?;
        let event = |review, findings: &[FindingId]| {
            event(review, findings).map(|record| recorded_by(record, by.as_deref()))
        };
        let held = self.held(ticket.id);
        let marks = Marks {
            blocks_main: &blocks_main,
            unasked: !asked,
            notes: &notes,
        };
        // Notes go on the PR, never into a fix round (review-rounds.md, 1j),
        // and before the record: a stop after it cannot lose them.
        self.post_notes(ticket, facts.pr, job, &notes)?;
        self.store
            .record_review_marked(held, kind, &commit, job, &findings, marks, event)?;
        self.defer_for_red_main(ticket)?;
        Ok(())
    }

    /// What the order of the review of `node` says of the placements it is
    /// owed to: empty when there is none. A job of `kind` that a dead pass
    /// began before the newest of them read the head without its decision, so
    /// it is discarded and the review starts afresh (t-1773).
    fn placed_review(
        &self,
        ticket: &Ticket,
        facts: &Facts,
        node: &str,
        kind: JobKind,
        member: Option<&str>,
    ) -> Result<String, Halt> {
        let pipeline = self.shape(ticket).pipeline;
        let owing: Vec<_> = pipeline.owing(node, facts).collect();
        if owing.is_empty() {
            return Ok(String::new());
        }
        let after = owing.iter().filter_map(|placed| placed.after).max();
        while let Some(job) = self.store.unfinished_job_of(ticket.id, kind, member)?
            && Some(job.id) <= after
        {
            self.jobs.stop(&job.key)?;
            let log = "discarded: it started before the ticket was placed at its review";
            self.finish_stopped(job.id, &job.key, log)?;
        }
        Ok(placed_review_section(self.store, ticket.id, &owing)?)
    }

    /// Main of `ticket`'s repo when the ticket carries the `fixes_main`
    /// mark and main is red; `None` otherwise, and then the normal rounds
    /// apply.
    pub(super) fn fixing_red_main(&self, ticket: &Ticket) -> Result<Option<RedMain>, PortError> {
        if !ticket.fixes_main {
            return Ok(None);
        }
        self.red_main(ticket)
    }

    /// While `ticket` fixes a red main, settle each open finding the
    /// reviewer did not mark `blocks_main` as a follow-up ticket, so only
    /// those go back to a fix (order.md, Amendment 2026-12-12). A `spec_gap`
    /// finding is deferred the same way; one marked `blocks_main` parks as
    /// any. Nothing is deferred while an open finding has the cause
    /// `environment`: that verify ran on a broken host and runs again. A
    /// finding of a review whose brief did not ask about red main (`unasked`)
    /// is not deferred: the reviewer never assessed `blocks_main`.
    /// How many findings it deferred.
    pub(super) fn defer_for_red_main(&self, ticket: &Ticket) -> Result<usize, Halt> {
        let open = self.store.open_findings(ticket.id)?;
        if open.is_empty() || self.fixing_red_main(ticket)?.is_none() {
            return Ok(0);
        }
        if open
            .iter()
            .any(|finding| finding.cause == crate::store::Cause::Environment)
        {
            return Ok(0);
        }
        let max = self.settings().title_max();
        let deferred: Vec<(FindingId, NewTicket)> = open
            .iter()
            .filter(|finding| !finding.blocks_main && !finding.unasked)
            .map(|finding| (finding.id, follow_up_ticket(ticket, finding, max)))
            .collect();
        if !deferred.is_empty() {
            self.store.defer_findings(
                self.held(ticket.id),
                &deferred,
                ticket.milestone.as_deref(),
            )?;
        }
        Ok(deferred.len())
    }

    /// The `second_review` node's review: a code review by a model family
    /// none of the ticket's build, fix and first review jobs used, of a head
    /// that touches the repo's `second_review` paths. With no family left
    /// it waits as a second review does, until `role` approves.
    pub(super) fn second_review_step(
        &self,
        at: StepRun<'_>,
        brief: String,
        asked: bool,
    ) -> Result<(), Halt> {
        let StepRun {
            step,
            ticket,
            facts,
            authors,
            ..
        } = at;
        let worktree = need(&facts.worktree, "a worktree")?;
        let commit = need(&facts.head, "a commit")?.clone();
        let paths = facts
            .second_review
            .as_ref()
            .map(|due| due.paths.join(", "))
            .unwrap_or_default();
        let brief = format!(
            "{brief}\n\n## Second review\n\nThe diff touches paths this repo names for a \
             second review: {paths}. Read the whole change, those paths most closely.\n\n{}",
            self.author_claims(ticket)?
        );
        // The first reviews' families, besides the authors': every review
        // job started up to the last first review the record names, a
        // failed attempt on a family included. Jobs after it are this
        // round's second review's own attempts.
        let events = self.events(ticket.id)?;
        let reviews = |second: bool| {
            events.iter().filter_map(move |event| match event {
                Event::Reviewed {
                    job, node, kind, ..
                } if (node
                    .as_deref()
                    .unwrap_or(crate::conductor::event::default_review_node(*kind))
                    == SECOND_REVIEW)
                    == second =>
                {
                    Some(*job)
                }
                _ => None,
            })
        };
        let last_first = reviews(false).max();
        let earlier_seconds: Vec<JobId> = reviews(true).collect();
        let mut firsts: Vec<String> = Vec::new();
        for job in self.store.jobs(ticket.id)? {
            if let Some(family) = job.family
                && matches!(job.kind, JobKind::Review | JobKind::Behaviour)
                && Some(job.id) <= last_first
                && !earlier_seconds.contains(&job.id)
                && !firsts.contains(&family)
            {
                firsts.push(family);
            }
        }
        let prefers = self.settings().models().review_family == ReviewFamily::PreferDifferent;
        let mut families = authors.to_vec();
        for family in &firsts {
            if !families.contains(family) {
                families.push(family.clone());
            }
        }
        let role = self
            .settings()
            .second_review()
            .as_ref()
            .map_or_else(String::new, |gate| gate.role.clone());
        let none_left = |step| {
            Halt::Wait(
                step,
                Wait::SecondReview(format!(
                    "no third model family is configured in the review list (used: {}): \
                     the merge waits for {role}'s approval of {commit} (`yard approve`)",
                    families.join(", ")
                )),
            )
        };
        // Under `prefer_different` no family is barred: the authors stay
        // the authors, and the first reviewers' families rank before them.
        let third = StepRun {
            authors: if prefers { authors } else { &families },
            ..at
        };
        let ran = self
            .step_spec(third, JobKind::Review, worktree, brief, Vec::new())
            .and_then(|mut spec| {
                spec.family_preference = prefers.then(|| Box::new(firsts.clone()));
                let read = Some(facts.placements);
                self.job_read(at.step, at.run, &spec, Some(&commit), read, None)
            });
        let (job, result) = match ran {
            Ok(Some(done)) => done,
            Ok(None) => return Ok(()),
            Err(Halt::Wait(step, Wait::NoModel(_))) if !prefers => return Err(none_left(step)),
            Err(Halt::Wait(step, Wait::Quota(_, out)))
                if !prefers
                    && out.iter().all(|why| {
                        families.iter().any(|family| {
                            *why == crate::ports::job_runner::live::family_why(family)
                        })
                    }) =>
            {
                return Err(none_left(step));
            }
            Err(halt) => return Err(halt),
        };
        let JobOutput::Review {
            findings,
            blocks_main,
            notes,
        } = result.output
        else {
            return Err(unusable(step, JobKind::Review, result));
        };
        let kind = ReviewKind::Code;
        let causes = findings.iter().map(|(_, cause)| *cause).collect();
        let event = |review, findings: &[FindingId]| {
            let (commit, findings) = (commit.clone(), findings.to_vec());
            Event::Reviewed {
                job,
                review,
                commit,
                findings,
                kind,
                causes,
                node: Some(SECOND_REVIEW.to_string()),
            }
            .to_record()
        };
        let by = self.recorded_by(job, JobKind::Review)?;
        let event = |review, findings: &[FindingId]| {
            event(review, findings).map(|record| recorded_by(record, by.as_deref()))
        };
        let held = self.held(ticket.id);
        let marks = Marks {
            blocks_main: &blocks_main,
            unasked: !asked,
            notes: &notes,
        };
        // Notes go on the PR, never into a fix round (review-rounds.md, 1j),
        // and before the record: a stop after it cannot lose them.
        self.post_notes(ticket, facts.pr, job, &notes)?;
        self.store
            .record_review_marked(held, kind, &commit, job, &findings, marks, event)?;
        self.defer_for_red_main(ticket)?;
        Ok(())
    }

    /// [`Self::step`]'s `Fix` arm, in its own frame (t-470).
    pub(super) fn fix_step(&self, at: StepRun<'_>, brief: String) -> Result<(), Halt> {
        let StepRun { ticket, facts, .. } = at;
        // A CI failure the `wait_ci` `fail` edge sent on: the `fix_ci` job.
        let shape = self.shape(ticket);
        if facts.fix_owed != Some(ParkReason::WorkflowEdit)
            && let Some(failure) = &facts.ci_failure
            && shape
                .pipeline
                .job_due(shape, facts, Step::Fix)
                .is_some_and(|node| node.kind == NodeType::Job(Brief::FixCi))
        {
            // A failure only in `mac_checks` is fixed on a Mac host.
            // Every check that failed on the head counts, also one main's
            // own red filtered out of `failure.checks`.
            let mut failed = failure.checks.clone();
            for name in failed_names(at.pr) {
                if !failed.iter().any(|known| known == name) {
                    failed.push(name.to_string());
                }
            }
            let brief = match self.to_mac(ticket, &failed)? {
                Some(section) => format!("{brief}\n\n{section}"),
                None => brief,
            };
            return self.fix_ci_step(at, brief, failure);
        }
        let worktree = need(&facts.worktree, "a worktree")?;
        // An existing first commit cannot be changed. Ask only while the
        // author can still save the test first; CI judges the commit itself.
        let brief = if bug_ticket(ticket)
            && !matches!(
                &facts.verdict,
                Some(Diagnosis::Confirmed { test: Some(_), .. })
                    | Some(Diagnosis::Confirmed {
                        test_patch: Some(_),
                        ..
                    })
            )
            && {
                let head = self.git.current_head(worktree)?;
                self.git.merge_base(worktree, &head)?.as_ref() == Some(&head)
            } {
            with_diagnosis(brief, facts, self.diagnosis_report(ticket.id)?, true)
        } else {
            brief
        };
        // A red main's fix sends only what leaves main red to a fix: a
        // pass that stopped after a review, or a mark set since, defers the
        // rest here. With nothing left, the next pass moves on.
        if facts.fix_owed.is_none()
            && self.defer_for_red_main(ticket)? > 0
            && self.store.open_findings(ticket.id)?.is_empty()
        {
            return Ok(());
        }
        // Findings held for surveyor wait on it, not on a fix.
        let mut findings = self.store.open_findings(ticket.id)?;
        findings.retain(|finding| !facts.surveyor.contains(&finding.id));
        // A group's failed check goes to this fix with the findings. A fix
        // of a CI failure or a held workflow change is sent neither.
        let failed_check = match facts.fix_owed {
            Some(ParkReason::CiFailed | ParkReason::WorkflowEdit) => None,
            _ => shape.pipeline.group_failure(facts),
        };
        let check_only = failed_check.filter(|_| findings.is_empty());
        if let Some(failure) = failed_check
            && self.judged_without_fix(ticket, facts, worktree, failure, check_only.is_some())?
        {
            return Ok(());
        }
        // A ruling on a `ci_failed` park: the fix is for CI, with the
        // ruling in the amendments, and is sent no finding.
        let brief = match facts.fix_owed {
            Some(ParkReason::CiFailed) => {
                findings.clear();
                let commit = need(&facts.pushed, "a pushed commit")?;
                let github = self.code_host.for_ticket(ticket.id);
                let logs = github.ended_failed_logs(&ticket.repo, commit)?;
                // Yardd's own round on that head, or a role's ruling.
                match &facts.ci_fix {
                    Some(fix) if &fix.commit == commit => {
                        // A failure only in `mac_checks` is fixed on a Mac
                        // host.
                        let failed: Vec<String> =
                            fix.checks.iter().chain(&fix.no_log).cloned().collect();
                        let brief = match self.to_mac(ticket, &failed)? {
                            Some(section) => format!("{brief}\n\n{section}"),
                            None => brief,
                        };
                        format!("{brief}\n\n{}", ci_fix_round(fix, &logs))
                    }
                    _ => {
                        // A role's ruling with no round of yardd's on this
                        // head: the checks failed on the head say where it
                        // is fixed.
                        let failed: Vec<String> = failed_names(at.pr)
                            .into_iter()
                            .map(str::to_string)
                            .collect();
                        let brief = match self.to_mac(ticket, &failed)? {
                            Some(section) => format!("{brief}\n\n{section}"),
                            None => brief,
                        };
                        format!("{brief}\n\n{}", ci_failure(commit, &logs))
                    }
                }
            }
            // A ruling sent a held workflow change back: the fix
            // acts on the ruling, on the paths the park named, and
            // is sent no finding (parks.md section 3b).
            Some(ParkReason::WorkflowEdit) => {
                findings.clear();
                let paths = self.held_paths(ticket.id)?;
                format!("{brief}\n\n{}", workflow_sent_back(&paths))
            }
            _ => brief,
        };
        // A ruling on a `surveyor` park: the fix acts on it.
        let brief = self.with_answered_park(ticket.id, facts, brief)?;
        let brief = match failed_check.and_then(|failure| {
            group_check::section(failure, check_only.is_some(), ticket.fixes_main)
        }) {
            Some(section) => format!("{brief}\n\n{section}"),
            None => brief,
        };
        let brief = match failed_check {
            Some(failure) => {
                let brief = self.with_rerun_first(facts, failure, brief)?;
                match self.host_failure_note(ticket.id, failure)? {
                    Some(note) => format!("{brief}\n\n{note}"),
                    None => brief,
                }
            }
            None => brief,
        };
        let round = facts.fixes + 1;
        let sent: Vec<FindingId> = findings.iter().map(|finding| finding.id).collect();
        let workflow = facts.fix_owed == Some(ParkReason::WorkflowEdit);
        // Under each finding a verify kept open, that verify's file,
        // line and `why`, as it wrote them (t-292).
        let quotes = self.verify_quotes(ticket.id, &sent)?;
        // One an earlier fix was sent and a later verify left open is
        // marked, and the brief asks what that fix assumed (t-1816).
        let survived = self.survived_fix(ticket.id, &sent)?;
        let findings = fix_quotes::with_quotes(findings, &quotes, &survived);
        let mut spec = self.step_spec(at, JobKind::Fix, worktree, brief, findings)?;
        spec.lane.fix_again = !survived.is_empty();
        spec.check_log = failed_check.map(|failure| failure.log.clone());
        let (job, result) = self.job(at.step, at.run, &spec, None)?;
        // The head is where the worktree is, not what the record says:
        // a crash after the commit leaves nothing to commit on the
        // resumed pass, and the record still holds the old head. A
        // fix that refuted every finding changed no file, so the head
        // stays and the verify judges the refutations on the report.
        let commit = match self.git.changed(worktree)? {
            true => {
                let message = match (workflow, check_only) {
                    (true, _) => format!("{}: the workflow change, as ruled", ticket.id),
                    (false, Some(_)) => format!("{}: fix the failed check", ticket.id),
                    (false, None) => {
                        format!("{}: fix review findings, round {round}", ticket.id)
                    }
                };
                self.commit_job_work(ticket.id, job, worktree, &message)?
            }
            false => self.git.current_head(worktree)?,
        };
        self.save_wip(ticket.id, job)?;
        // The fix's claims and evidence are its form's: a finding it
        // gave no `fixed` claim for is unclaimed, and shown to the
        // verify first. A fix that recorded no form claims nothing.
        let form = self
            .store
            .handoff(job)?
            .map(|handoff| handoff.form)
            .unwrap_or_default();
        let claims: Vec<(FindingId, String)> = form_claims(&form)
            .into_iter()
            .map(|(id, word, line)| (id, format!("{word}: {line}")))
            .collect();
        let unclaimed: Vec<FindingId> = sent
            .iter()
            .copied()
            .filter(|id| {
                !form_claims(&form)
                    .iter()
                    .any(|(of, word, _)| of == id && word == "fixed")
            })
            .collect();
        // Each finding's evidence goes in with `fix.done`, commit or
        // none: a fix that only measured still reaches the verify
        // and the PR body. Evidence for a finding it was not sent is
        // noted and left out.
        let mut evidence_notes = Vec::new();
        let mut events = Vec::new();
        // A claim that answers a verify's reason as not fixed or
        // already fixed and quotes none of it is a smell (D-292-1).
        for (finding, line, why) in fix_quotes::unquoted_answers(&form_claims(&form), &quotes) {
            events.push(Event::PipelineSmell {
                job,
                finding,
                smell: fix_quotes::WHY_NOT_QUOTED.to_string(),
                line,
                why,
            });
        }
        for (finding, text) in form_evidence(&form) {
            match sent.contains(&finding) {
                true => events.push(Event::FindingEvidence { job, finding, text }),
                false => evidence_notes.push(evidence::Note {
                    finding,
                    case: evidence::Case::NotSent,
                }),
            }
        }
        if let Some(text) = form_free_evidence(&form) {
            events.push(Event::FixEvidence { job, text });
        }
        let node = self.job_node(ticket, facts, Step::Fix, Brief::Fix);
        events.push(match check_only {
            Some(_) => Event::CheckFixed {
                job,
                commit,
                report: Some(result.log),
                node,
            },
            None => Event::Fixed {
                job,
                commit,
                round,
                report: Some(result.log),
                findings: sent,
                unclaimed,
                evidence_notes,
                claims,
                node,
            },
        });
        if let Some(failure) = check_only
            && let Some(Event::CheckFixed { commit, .. }) = events.last()
            && *commit == failure.commit
            && self.passes_unchanged(facts, failure)
        {
            let commit = commit.clone();
            events.push(Event::CheckRerunPassed { job, commit });
        }
        // Yardd's own CI fix round whose job says the failure is not the
        // change's parks as a fix that failed CI does (D-847-1). The park is
        // written with `fix.done`, so a pass that dies between them cannot
        // lose the job's report.
        let mut park = None;
        if let Some(fix) = &facts.ci_fix
            && let Some(reason) = form["not_this_change"].as_str().map(str::trim)
            && !reason.is_empty()
        {
            let reason: String = reason.chars().take(NOT_THIS_CHANGE_CHARS).collect();
            let checks: Vec<&str> = fix
                .checks
                .iter()
                .chain(&fix.no_log)
                .map(String::as_str)
                .collect();
            park = Some(ParkReport {
                step: Step::Fix,
                reason: ParkReason::CiFailed,
                seen: format!(
                    "CI failed on {}; fix job: not this change's: {reason}",
                    checks.join(", ")
                ),
                logs: Vec::new(),
            });
        }
        let mut rows = events
            .iter()
            .map(Event::to_row)
            .collect::<Result<Vec<_>, _>>()
            .map_err(StoreError::Json)?;
        if let Some(report) = park.as_mut() {
            rows.push(self.parked_row(report)?);
        }
        self.store.append_held_all(self.held(ticket.id), &rows)?;
        match park {
            Some(report) => Err(Halt::Parked(report)),
            None => Ok(()),
        }
    }

    /// [`Self::step`]'s `Verify` arm, in its own frame (t-470).
    pub(super) fn verify_step(&self, at: StepRun<'_>, brief: String) -> Result<(), Halt> {
        let StepRun {
            step,
            ticket,
            facts,
            ..
        } = at;
        let worktree = need(&facts.worktree, "a worktree")?;
        let commit = need(&facts.head, "a commit")?.clone();
        let base = need(&facts.fix_base, "the commit before the fix")?;
        // A fix that changed no file is not pushed, so its evidence
        // reaches the PR body here. Idempotent, as at a push.
        if base == &commit {
            self.set_pr_body(ticket, facts)?;
        }
        // The CI fixes this verify reads (t-1774).
        let ci = facts.ci_fix_verify.as_ref();
        let ci_note = match ci {
            Some(ci) => {
                let fixes = ci
                    .fixes
                    .iter()
                    .map(|(job, checks)| Ok((*job, &checks[..], self.store.handoff(*job)?)))
                    .collect::<Result<Vec<_>, StoreError>>()?;
                Some(ci_verify_note(&format!("{}..{commit}", ci.from), &fixes))
            }
            None => None,
        };
        let ci_alone = ci.is_some_and(|ci| ci.alone);
        let mut findings = self.store.open_findings(ticket.id)?;
        // A group's review may raise findings beside this verify: no fix has
        // answered them.
        if at.member.is_some() {
            findings.retain(|finding| !facts.beside.contains(&finding.id));
        }
        let diff = match base == &commit {
            _ if ci_alone && findings.is_empty() => format!(
                "`git diff {base}..{commit}`: the CI fix and any repair of it. The section \
                 about it below says what `new` takes."
            ),
            true => format!(
                "The fix changed no file: the head is still {commit} and the diff is \
                 empty. Judge each refutation on the evidence in the fix report."
            ),
            false => format!(
                "`git diff {base}..{commit}`: judge the findings against it, and add \
                 only a new P1 on a line this diff added or changed. When no finding \
                 was sent, the section \"No finding was sent\" below says what else \
                 `new` takes. Where a section about a CI fix is below, it says what \
                 else `new` takes on that fix's lines, deleted ones included."
            ),
        };
        // The fix's claims, from its form.
        let report = match &facts.fix_claims[..] {
            [] => "(the fix recorded no claims)".to_string(),
            claims => claims
                .iter()
                .map(|(id, line)| format!("- F-{}: {line}", id.0))
                .collect::<Vec<_>>()
                .join("\n"),
        };
        let claims = self.author_claims(ticket)?;
        // A fix a placement sent no finding: the verify judges it against
        // the placing decision, and names no id (t-1237).
        let decision = match (&facts.placed_decision, findings.is_empty()) {
            (Some(name), true) if !ci_alone => self
                .store
                .decisions(ticket.id)?
                .into_iter()
                .find(|ruled| ruled.name() == *name)
                .map(|ruled| (name.clone(), ruled.text))
                .or_else(|| Some((name.clone(), String::new()))),
            _ => None,
        };
        let placed = no_findings_note(
            !findings.is_empty(),
            decision
                .as_ref()
                .map(|(name, text)| (name.as_str(), text.as_str())),
            ci_note.as_deref(),
            ci_alone,
        );
        let brief = format!(
            "{brief}\n\n{claims}\n## Fix diff\n\n{diff}\n\n## Fix report\n\nThe fix job's \
             claims, one per finding it named (`fixed`, `not_a_defect` or `cannot`, \
             with its line), to check, not facts:\n\n{report}{}{}{}{placed}\n\n\
             ## Title limit\n\nEach title in `titles` is at most {} characters.",
            free_evidence_note(facts.free_evidence.as_ref()),
            unmatched_notes(&findings, facts),
            unquoted_note(&facts.unquoted, &facts.open_findings, &commit),
            self.settings().title_max(),
        );
        // A verify of a red main's fix may mark a new finding that leaves
        // main red, as a review may (t-683).
        let brief = match self.fixing_red_main(ticket)? {
            Some(red) => format!("{brief}\n\n{}", red_main_verify(&ticket.repo, &red)),
            None => brief,
        };
        // A verify left behind by a pass that died judged the fix on
        // the commit it started on: on another head, such as one
        // adopted since, it is discarded and a fresh one runs.
        let (job, result) = self.step_job(
            at,
            JobKind::Verify,
            worktree,
            brief,
            claimed(findings.clone(), facts),
            Some(&commit),
        )?;
        let JobOutput::Verify {
            mut open,
            new,
            blocks_main,
            surveyor,
            preexisting,
            mut causes,
            elsewhere,
            reading,
            quotes,
            titles,
            mut failed,
        } = result.output
        else {
            return Err(unusable(step, JobKind::Verify, result));
        };
        // A cause `environment` with no failed command is no evidence the
        // host failed (t-819): the form refuses it, and one that arrives
        // anyway (an old brief, a form bypassed) is dropped, with its
        // rejected `failed` entry. So is an `environment` cause that stands
        // from before the evidence was asked for, when this verify leaves it
        // out and no verify gave it a command. The finding keeps its earlier
        // cause, or, when that one is `environment` with no command, takes
        // `implementation` in the store and the event alike. It needs no
        // quote and goes to a fix; this verify does not count it toward
        // `finding_stuck` (D-819-1).
        let evidenced = |id: &FindingId| {
            facts
                .verify_failed
                .iter()
                .any(|(known, text)| known == id && names_the_failure(text))
        };
        let mut refused: Vec<FindingId> = causes
            .iter()
            .filter(|(id, cause)| {
                *cause == crate::store::Cause::Environment
                    && !failed
                        .iter()
                        .any(|(known, text)| known == id && names_the_failure(text))
            })
            .map(|(id, _)| *id)
            .collect();
        for id in &open {
            let stands = !causes.iter().any(|(known, _)| known == id)
                && facts.causes.iter().any(|(known, cause)| {
                    known == id && *cause == crate::store::Cause::Environment
                });
            if stands && !evidenced(id) {
                refused.push(*id);
            }
        }
        causes.retain(|(id, _)| !refused.contains(id));
        failed.retain(|(id, _)| !refused.contains(id));
        for id in &refused {
            let environment = facts
                .causes
                .iter()
                .any(|(known, cause)| known == id && *cause == crate::store::Cause::Environment);
            if environment {
                causes.push((*id, crate::store::Cause::Implementation));
            }
        }
        let refused: Vec<FindingId> = refused.into_iter().filter(|id| open.contains(id)).collect();
        // An open finding needs a line, quoted from the verified
        // commit, that still shows it, and why the fix's test does
        // not cover it; without both it is unverified (D-203-1). A
        // finding held for surveyor, or whose cause is `environment`,
        // is not a defect on a line.
        let mut unquoted = Vec::new();
        for id in &open {
            let environment = causes
                .iter()
                .chain(&facts.causes)
                .find(|(known, _)| known == id)
                .is_some_and(|(_, cause)| *cause == crate::store::Cause::Environment);
            if surveyor.contains(id) || environment || refused.contains(id) {
                continue;
            }
            let quoted = match quotes.iter().find(|(known, _)| known == id) {
                Some((_, quote)) if !quote.why.trim().is_empty() => {
                    self.git
                        .has_line(worktree, &commit, &quote.file, &quote.line)?
                }
                _ => false,
            };
            if !quoted {
                unquoted.push(*id);
            }
        }
        // A job taken up from a dead pass was sent what it was started with,
        // not what this pass read.
        let sent: Vec<FindingId> = match self.store.job_sent(job)? {
            Some(sent) => sent,
            None => findings.iter().map(|finding| finding.id).collect(),
        };
        // A title key that names no pre-existing finding and no
        // `elsewhere` string is ignored, and the verify's event
        // records it (descriptions.md, section 7).
        let max = self.settings().title_max();
        let stray: Vec<&str> = titles
            .keys()
            .filter(|key| match title_key(key) {
                Some(TitleKey::Finding(id)) => !preexisting.contains(&id),
                Some(TitleKey::Elsewhere(n)) => n >= elsewhere.len(),
                None => true,
            })
            .map(String::as_str)
            .collect();
        let mut warnings: Vec<String> = Vec::new();
        if !stray.is_empty() {
            warnings.push(format!(
                "`titles` names no pre-existing finding or `elsewhere` string: {}; ignored",
                stray.join(", ")
            ));
        }
        // A pre-existing finding or an `elsewhere` string is filed as a
        // ticket only when the code it cites is on main as it says: a
        // branch behind main can make main's later changes read as the
        // branch's (D-506-1). One that fails stays on this ticket, closed,
        // and the verify's event says it was not found on main. One citing
        // code the merge-base lacks is this branch's: it stays open here, or,
        // as an `elsewhere` string, is not filed (t-1024) and becomes an open
        // finding with the cause `branch` (t-1034).
        let mut filed_preexisting = Vec::new();
        for finding in findings
            .iter()
            .filter(|finding| preexisting.contains(&finding.id))
        {
            if self.branch_added(worktree, &commit, &finding.body)? {
                if !open.contains(&finding.id) {
                    open.push(finding.id);
                }
                causes.retain(|(id, _)| *id != finding.id);
                causes.push((finding.id, crate::store::Cause::Implementation));
                let id = finding.id.0;
                warnings.push(format!(
                    "finding {id} cites code the branch added, not at the merge-base; kept open"
                ));
            } else if self.holds_on_main(worktree, &finding.body)? {
                let title = given_title(&titles, TitleKey::Finding(finding.id));
                filed_preexisting
                    .push((finding.id, preexisting_ticket(ticket, finding, title, max)));
            } else {
                // Listed as pre-existing, so `older` whether or not a ticket
                // is filed (review-rounds.md, sections 1a-1b).
                causes.retain(|(id, _)| *id != finding.id);
                causes.push((finding.id, crate::store::Cause::Older));
                warnings.push(format!(
                    "finding {} not found on main as cited; no ticket filed",
                    finding.id.0
                ));
            }
        }
        let preexisting = filed_preexisting;
        let mut filed_elsewhere = Vec::new();
        let mut branch = Vec::new();
        for (n, text) in elsewhere.into_iter().enumerate() {
            if self.branch_added(worktree, &commit, &text)? {
                warnings.push(format!(
                    "elsewhere:{n} cites code the branch added, not at the merge-base; kept open, cause branch: {text}"
                ));
                if !branch.contains(&text) {
                    branch.push(text);
                }
            } else if self.holds_on_main(worktree, &text)? {
                let title = given_title(&titles, TitleKey::Elsewhere(n));
                let new = sighting_ticket(ticket, &text, title, max);
                filed_elsewhere.push((text, new));
            } else {
                warnings.push(format!(
                    "elsewhere:{n} not found on main as cited; no ticket filed: {text}"
                ));
            }
        }
        let elsewhere = filed_elsewhere;
        // A verify whose every failed command is a slot wait yardd recorded
        // for it is run again, whatever else is open (parks.md section 1).
        // Its verdict is not recorded, so nothing closes and no fix starts;
        // its new and branch findings are kept for the next verify and its
        // `elsewhere` defects on main are filed. Use the
        // effective causes after refusing unsupported environment claims
        // and filing findings.
        let current = self.store.open_findings(ticket.id)?;
        let mut environment = current
            .iter()
            .filter(|finding| open.contains(&finding.id))
            .filter(|finding| !preexisting.iter().any(|(filed, _)| *filed == finding.id))
            .filter(|finding| {
                causes
                    .iter()
                    .find(|(known, _)| *known == finding.id)
                    .map_or(finding.cause, |(_, cause)| *cause)
                    == crate::store::Cause::Environment
            })
            .peekable();
        // A cause that stands keeps the command an earlier verify named.
        if environment.peek().is_some()
            && failed.iter().all(|(_, text)| is_slot_wait(text))
            && environment.all(|finding| {
                failed
                    .iter()
                    .chain(&facts.verify_failed)
                    .find(|(known, _)| *known == finding.id)
                    .is_some_and(|(_, text)| is_slot_wait(text))
            })
            && self.recorded_slot_wait(ticket.id, job)?.is_some()
        {
            let node = self.shape(ticket).pipeline.verify_node(facts).to_string();
            self.store.keep_verify_findings(
                self.held(ticket.id),
                NewFindings {
                    commit: &commit,
                    job,
                    new: &new,
                    blocks_main: &blocks_main,
                    branch: &branch,
                },
                &elsewhere,
                |findings| {
                    Event::VerifyFindingsKept {
                        job,
                        commit: commit.clone(),
                        findings: findings.to_vec(),
                        node: Some(node),
                    }
                    .to_row()
                },
            )?;
            if let Some(wait) = self.blocked_on_slots(step, ticket.id, job, &result.log)? {
                return Err(wait);
            }
        }
        let warning = (!warnings.is_empty()).then(|| warnings.join("\n"));
        // Closing, filing, the new findings and `verify.done` go in
        // together, so the record never shows a verify without what it
        // closed, filed and added.
        let event =
            |open: &[FindingId], surveyor: &[FindingId], causes: &Causes, unsent: &[FindingId]| {
                let (open, surveyor) = (open.to_vec(), surveyor.to_vec());
                let commit = commit.clone();
                Event::Verified {
                    reading: reading.clone(),
                    job,
                    commit,
                    unquoted: unquoted
                        .iter()
                        .copied()
                        .filter(|id| open.contains(id))
                        .collect(),
                    failed: failed
                        .iter()
                        .filter(|(id, _)| open.contains(id))
                        .cloned()
                        .collect(),
                    refused: refused
                        .iter()
                        .copied()
                        .filter(|id| open.contains(id))
                        .collect(),
                    unsent: unsent.to_vec(),
                    open,
                    surveyor,
                    causes: causes.clone(),
                    node: Some(self.shape(ticket).pipeline.verify_node(facts).to_string()),
                    warning: warning.clone(),
                }
                .to_record()
            };
        let verdict = Verdict {
            commit: &commit,
            job,
            sent: &sent,
            open: &open,
            surveyor: &surveyor,
            new: &new,
            blocks_main: &blocks_main,
            preexisting: &preexisting,
            causes: &causes,
            elsewhere: &elsewhere,
            branch: &branch,
        };
        let by = self.recorded_by(job, JobKind::Verify)?;
        let event =
            |open: &[FindingId], surveyor: &[FindingId], causes: &Causes, unsent: &[FindingId]| {
                event(open, surveyor, causes, unsent)
                    .map(|record| recorded_by(record, by.as_deref()))
            };
        self.store
            .record_verify(self.held(ticket.id), verdict, event)?;
        self.defer_for_red_main(ticket)?;
        Ok(())
    }
}

/// A verify's failed evidence, as the form writes it, "`<command>`: <last
/// error line>", with both parts filled. One that arrives without them (a
/// form bypassed) is no evidence the host failed (t-819).
fn names_the_failure(text: &str) -> bool {
    let Some(rest) = text.trim().strip_prefix('`') else {
        return false;
    };
    // The command may hold backticks itself, so any "`:" may be the one
    // that ends it: the text names the failure when some split leaves both
    // parts filled.
    rest.match_indices("`:").any(|(at, delimiter)| {
        !rest[..at].trim().is_empty() && !rest[at + delimiter.len()..].trim().is_empty()
    })
}

/// Whether the error line of a verify's failed evidence, "`<command>`:
/// <last error line>", is `yard slot run` giving up on a slot
/// ([`crate::cli::slot_run::no_slot_line`]). The command is not read: it may
/// quote that line and fail for another reason.
fn is_slot_wait(text: &str) -> bool {
    text.rsplit_once("`:").is_some_and(|(_, error)| {
        let error = error.trim_start();
        let error = error.strip_prefix("yard: ").unwrap_or(error);
        error.starts_with("no build slot")
    })
}

/// The names of the failed checks on a ready read; none on any other.
fn failed_names(pr: Option<&PrRead>) -> Vec<&str> {
    match pr {
        Some(PrRead::Ready(snapshot)) => snapshot
            .checks
            .iter()
            .filter(|check| check.state == CheckState::Failed)
            .map(|check| check.name.as_str())
            .collect(),
        _ => Vec::new(),
    }
}
