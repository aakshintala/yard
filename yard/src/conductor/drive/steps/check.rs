//! Check, CI rerun and merge-of-main step arms and their exclusive helpers.
//!
//! Edit this module for checks and CI recovery step behavior.

use super::*;

impl Conductor<'_> {
    /// [`Self::step`]'s `Check` arm, in its own frame (t-470).
    pub(in crate::conductor::drive) fn check_step(
        &self,
        at: StepRun<'_>,
        brief: String,
    ) -> Result<(), Halt> {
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
                        self.host,
                        host = crate::config::shown_host(host)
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
    pub(in crate::conductor::drive) fn rerun_ci_step(&self, at: StepRun<'_>) -> Result<(), Halt> {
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
        // No Actions run could be rerun for the suspected flake. A fresh
        // failure is still a failure, but another fix round could only make
        // the same request and loop. Leave the failed check for the taker.
        if let Some(commit) = facts
            .flake_no_runs
            .as_ref()
            .filter(|commit| Some(*commit) == facts.pushed.as_ref())
        {
            let github = self.code_host.for_ticket(ticket.id);
            match github.failed_runs(&ticket.repo, commit)? {
                crate::ports::github::FailedRuns::NotDone => {
                    return Err(Halt::Wait(Step::WaitCi, Wait::FailedRunNotDone));
                }
                crate::ports::github::FailedRuns::Done(runs) if runs.is_empty() => {
                    return Err(Halt::Park(ParkReport {
                        step: Step::WaitCi,
                        reason: ParkReason::CiFailed,
                        seen: format!(
                            "CI still failed on {} after no failed Actions run was available to rerun",
                            failed_names(pr).join(", ")
                        ),
                        logs: Vec::new(),
                    }));
                }
                crate::ports::github::FailedRuns::Done(_) => {}
            }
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
    pub(in crate::conductor::drive) fn merge_main_step(
        &self,
        at: StepRun<'_>,
        brief: String,
    ) -> Result<(), Halt> {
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
}
