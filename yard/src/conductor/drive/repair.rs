//! Repair jobs after a failed check or merge, and the reads of a red main.

use super::*;
use crate::ports::github::main_state_cache::{self, BaseReading};
use crate::ticket_state::event::MainRedSnapshot;
use std::sync::atomic::Ordering;

/// One counted check a finished run of main failed.
#[derive(Clone)]
pub(super) struct FinishedFailure {
    pub(super) commit: CommitSha,
    check: String,
    pub(super) tests: Vec<String>,
}

/// Tell a pre-build merge repair about the test committed by diagnosis.
fn with_pending_diagnosis_test(brief: String, facts: &Facts) -> String {
    if !facts.build_refresh_pending || facts.diagnosis_built {
        return brief;
    }
    let Some(Diagnosis::Confirmed {
        test: Some(test),
        test_patch: Some(_),
        ..
    }) = &facts.verdict
    else {
        return brief;
    };
    format!(
        "{brief}\n\n## Expected diagnosis test failure\n\n\
         The diagnosis added `{test}` and saw it fail; it is expected to fail until the build fixes the bug. \
         Run the required checks and tests, including this test when they select it. \
         If this test is the only failure apart from failures in code identical to main's, \
         commit the merge and end `done`, naming this test in `traps`. \
         Any other failure still requires `blocked` unless it meets the unfinished-work exception in the merge brief. \
         Do not change or weaken the test."
    )
}

impl Conductor<'_> {
    /// Start the job that made the head again, with its brief and the failed
    /// check, and record its commit as `check.repaired`. A repair that leaves
    /// the head where it was is recorded as `check.unchanged`: the check runs
    /// again on it, a pass goes on, and a failure parks with no repair. A pass that died while the job ran waits on that job, and one
    /// that died after it finished takes its commit. A head that no build or
    /// fix job made, with no repair job started, is not sent back: it is
    /// recorded as moved and the check runs on it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn repair(
        &self,
        ticket: &Ticket,
        run: RunId,
        facts: &Facts,
        worktree: &Worktree,
        failure: &CheckFailed,
        brief: String,
        authors: Vec<String>,
    ) -> Result<(), Halt> {
        // A head no build or fix made (a merge) goes back to a fix job, when
        // a ruling asked for the repair.
        // A placement at `build` names the build job, even when a fix made
        // the head (t-912).
        let placed_build = facts.placed.as_deref() == Some("build") && !facts.placed_repaired;
        let host_note = self.host_failure_note(ticket.id, failure)?;
        let kind = match (facts.head_job, &facts.answering) {
            (Some(JobKind::Fix), Some(_)) if placed_build => JobKind::Build,
            (Some(kind), _) => kind,
            (None, Some(_)) => JobKind::Fix,
            // A repair placed on a head a clean merge of main made: no job
            // made it, and the placement's decision is the ruling (t-1037).
            (None, None) if failure.job == JobId(0) => JobKind::Fix,
            // A host check's first failure on such a head: there is no
            // earlier job to send back, and it is still fixed here.
            (None, None) if host_note.is_some() => JobKind::Fix,
            // Its failure recorded, with no ruling yet (the park after it
            // was not recorded): park on it, so a ruling can start the fix.
            (None, None) => {
                return Err(Halt::Park(ParkReport {
                    step: Step::Check,
                    reason: ParkReason::JobFailed,
                    seen: format!("the {} job failed", JobKind::Check),
                    logs: vec![failure.log.clone()],
                }));
            }
        };
        // A repair job of an earlier pass: still running, or finished with its
        // event not yet recorded. Either way it is this failure's one repair,
        // and the head may already be its commit. Only a fresh repair needs the
        // head to be the one the record gives. The failure's check is the
        // newest check job: one a park named by its log has no id of its own.
        let jobs = self.store.jobs(ticket.id)?;
        let checked = jobs
            .iter()
            .filter(|job| job.kind == JobKind::Check)
            .map(|job| job.id);
        let checked = checked.fold(failure.job, JobId::max);
        // A repair or build the ticket was placed at is a job from after the
        // placement, whether its head's check failed or has no result: an
        // earlier one that finished unrecorded is not it (t-1534).
        let placed = failure.job == JobId(0) || self.placed_repair_owed(ticket, facts);
        let placed_after = match placed {
            true => self.placed_after(ticket.id, facts)?,
            false => JobId(0),
        };
        let newest = jobs
            .into_iter()
            .rev()
            .find(|job| job.kind == kind && job.id > checked);
        let running = newest.as_ref().is_some_and(|job| job.state.is_none());
        let left_running = running && newest.as_ref().is_some_and(|job| job.id <= placed_after);
        let recovered = newest
            .filter(|job| job.id > placed_after && job.state == Some(JobState::Succeeded))
            .filter(|job| !self.asked_question(job.id));
        let continuing = self
            .unfinished_pending(ticket.id, Step::Check, kind, None)?
            .is_some_and(|(job, _)| job > checked && job > placed_after);
        if !running
            && recovered.is_none()
            && !continuing
            && self.worktree_moved(ticket.id, worktree, &failure.commit)?
        {
            return Ok(());
        }
        let (brief, findings) = match kind {
            // The findings the fix was sent, though a verify may have closed
            // them since: a failed check on a merge of main comes after it.
            JobKind::Fix if !facts.fix_findings.is_empty() => {
                let findings = self.store.findings_named(ticket.id, &facts.fix_findings)?;
                (brief, findings)
            }
            JobKind::Fix => {
                let mut findings = self.store.open_findings(ticket.id)?;
                findings.retain(|finding| !facts.surveyor.contains(&finding.id));
                (brief, findings)
            }
            _ => (
                with_diagnosis(brief, facts, self.diagnosis_report(ticket.id)?, false),
                Vec::new(),
            ),
        };
        // On a red main the job is told what fails there, and may end
        // blocked on it rather than fix what is main's. The ticket marked to
        // fix main is not.
        let brief = match recovered.is_none() && !ticket.fixes_main {
            true => format!("{brief}{}", super::pr::MAIN_RED_SLOT),
            false => brief,
        };
        let brief = self.with_answered_park(ticket.id, facts, brief)?;
        let brief = self.with_rerun_first(facts, failure, brief)?;
        let brief = match host_note {
            Some(note) => format!("{brief}\n\n{note}"),
            None => brief,
        };
        let brief = format!("{brief}{}", self.known_flakes_note(&failure.tests)?);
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
            kind,
            worktree: worktree.path.clone(),
            brief,
            revision: ticket.revision,
            findings,
            authors,
            family_preference: None,
            builder: None,
            tier: self.tier(ticket.id, Step::Check, kind)?,
            check_log: None,
            repair: Some(CheckFailure {
                tests: failure.tests.clone(),
                running: failure.running.clone(),
                log: failure.log.clone(),
            }),
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            lane: Default::default(),
            token_limit: None,
            slot: None,
            build_only: false,
            failed_first: Vec::new(),
            compare_base: false,
        };
        if left_running {
            self.wait_out_earlier_repair(run, &spec)?;
        }
        let job = match recovered {
            Some(done) => done.id,
            // A retry (the first job never reached a model) is judged as the
            // first job is.
            None => loop {
                self.told_main_red.store(false, Ordering::Relaxed);
                let (job, state, result, retried) =
                    self.run_job(Step::Check, run, &spec, None, true)?;
                if retried {
                    continue;
                }
                // Blocked on main: no round is spent, and the check runs
                // again once main is green and merged in.
                // An adopted job received its brief in the earlier pass;
                // main may have changed since then.
                if let (JobState::Failed, JobOutput::MainRed { what }) = (state, &result.output)
                    && !ticket.fixes_main
                    && (running && !left_running
                        || self.told_main_red.load(Ordering::Relaxed)
                        || self.local_main_read(ticket)?.0.is_some())
                {
                    let event = self.check_main_red(
                        ticket,
                        job,
                        failure.commit.clone(),
                        what.clone(),
                        failure.tests.clone(),
                    )?;
                    return Ok(self.append(ticket.id, &event)?);
                }
                match state {
                    JobState::Succeeded => break job,
                    _ => return Err(self.job_failed(Step::Check, &spec, job, result)?),
                }
            },
        };
        let commit = match self.git.changed(worktree)? {
            true => {
                let message = format!("{}: repair the local check", ticket.id);
                self.commit_job_work(ticket.id, job, worktree, &message)?
            }
            false => self.git.current_head(worktree)?,
        };
        self.save_wip(ticket.id, job)?;
        // A repair that left the head as it was says the check passes as it
        // stands: the check runs again on it before anything parks, since
        // the failure may have been the host's. A pass goes on; a failure
        // parks with no second repair (parks.md section 3a).
        let event = match commit == failure.commit {
            true if self.passes_unchanged(facts, failure) => {
                Event::CheckRerunPassed { job, commit }
            }
            true => Event::CheckUnchanged { job, commit },
            false => Event::CheckRepaired {
                job,
                commit,
                node: self.job_node(ticket, facts, Step::Check, Brief::Repair),
            },
        };
        Ok(self.append(ticket.id, &event)?)
    }

    /// Wait on the repair left running from before the placement, so no job
    /// starts beside it. However it ends, a failure, a red main, a question
    /// or a block included, its outcome is not the placed repair's: it parks
    /// nothing and spends no retry, and the placed one starts next (t-1534).
    /// Only `yard job stop` still parks, since a person stopped the ticket's
    /// work; the placement is kept for the unpark.
    #[inline(never)]
    fn wait_out_earlier_repair(&self, run: RunId, spec: &JobSpec) -> Result<(), Halt> {
        match self.run_job(Step::Check, run, spec, None, false) {
            Ok(_) => {}
            Err(Halt::Park(report)) if report.reason != ParkReason::Stopped => {}
            Err(halt) => return Err(halt),
        }
        // Its end is written now: a job still unfinished would be taken up
        // again in place of the placed one.
        Ok(self.store.write_held(self.held(spec.ticket), || Ok(()))?)
    }

    /// Identify the original repair merge and the newest main it contains.
    pub(super) fn repair_lineage(
        &self,
        worktree: &Worktree,
        head: &CommitSha,
        main: &CommitSha,
        commit: &CommitSha,
    ) -> Result<Option<(CommitSha, CommitSha, bool)>, PortError> {
        let mut at = commit.clone();
        let mut newest_main = None;
        loop {
            match &self.git.parents(worktree, &at)?[..] {
                [first, second] if first == head => {
                    let valid = second == main || self.git.is_ancestor(worktree, main, second)?;
                    return Ok(valid.then(|| {
                        let multiple = newest_main.is_some();
                        (
                            at.clone(),
                            newest_main.unwrap_or_else(|| second.clone()),
                            multiple,
                        )
                    }));
                }
                [first, second]
                    if self.git.merge_base(worktree, second)?.as_ref() == Some(second) =>
                {
                    newest_main.get_or_insert_with(|| second.clone());
                    at = first.clone();
                }
                [only] if only != head => at = only.clone(),
                _ => return Ok(None),
            }
        }
    }

    /// Send the merge of main left in progress to a fix job with the merge
    /// brief, and judge the worktree it leaves: a clean tree whose head is a
    /// merge commit of the head before and `main` or a later main, followed
    /// only by commits or merges of current main, with no conflict markers,
    /// is recorded as `merge.repaired` with the newest main merged. Multiple
    /// merges require full reviews. Anything else
    /// puts the worktree back at the head before and parks with
    /// `merge_conflict`. A pass that died while the job ran waits on that job,
    /// and one that died after it finished judges what it left: the job is
    /// found by `main`, recorded as its commit. In a worktree made again since
    /// the merge started, main is merged again before a new job starts.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn repair_merge(
        &self,
        ticket: &Ticket,
        run: RunId,
        facts: &Facts,
        worktree: &Worktree,
        pending: &MergeRepair,
        brief: String,
        authors: Vec<String>,
    ) -> Result<(), Halt> {
        let head = need(&facts.head, "a commit")?;
        let main = &pending.main;
        // The conflicted files a `generated` glob matches were taken from
        // main's copy when the merge started: they are regenerated, not
        // merged, so a merge with no other conflict needs no fix job.
        let regenerates = self.regenerates(&pending.files);
        let generated: Vec<&String> = regenerates.iter().flat_map(|entry| &entry.paths).collect();
        let generated_paths: Vec<String> = generated.iter().map(|path| (*path).clone()).collect();
        let text: Vec<String> = pending
            .files
            .iter()
            .filter(|file| !generated.contains(file))
            .cloned()
            .collect();
        // Only the regenerate command runs when nothing else conflicts,
        // unless a ruling released the park: a ruling always reaches a model
        // job, so the fix job runs with it, the generated paths and the park
        // naming the command's failure in its brief (t-912).
        let mechanical = text.is_empty() && !regenerates.is_empty() && facts.answering.is_none();
        let mut why_failed = None;
        // The newest fix job started on `main`: running, it is waited on;
        // finished, it is judged, unless its failure was a refusal whose retry
        // is recorded and has not started yet: that retry is still to run.
        // A job ended before the runner started it (a restart while it waited
        // for a slot) ran nothing: a new job runs in its place. A job someone
        // stopped judged nothing either: a new one carries on with the merge
        // (parks.md section 2).
        let repair_jobs: Vec<_> = self
            .store
            .jobs(ticket.id)?
            .into_iter()
            .rev()
            .take_while(|job| pending.after_job.is_none_or(|after| job.id > after))
            .filter(|job| job.kind == JobKind::Fix && job.commit.as_ref() == Some(main))
            .collect();
        let newest = repair_jobs.first().cloned();
        let has_job = newest.is_some();
        let mut interrupted = false;
        let mut newest_blocked = false;
        for (index, job) in repair_jobs.iter().enumerate() {
            let blocked = self
                .store
                .handoff(job.id)?
                .is_some_and(|handoff| handoff.outcome == "blocked");
            if index == 0 {
                newest_blocked = blocked;
            }
            if blocked || self.stopped_job(ticket.id, job.id)?.is_some() {
                interrupted = true;
                break;
            }
        }
        // A stopped or blocked job can have committed its merge before it ended.
        // Unpark adopts that commit as the head, but the repair is still owed.
        // Judge a replacement job against the head at which the merge began,
        // and only when the adopted head actually contains that merge. This
        // also holds after a restart while the replacement job is running.
        let mut original_head = None;
        if !pending.rerooted && interrupted {
            let started =
                self.store
                    .newest_named(ticket.id, &["merge.repair_started"], i64::MAX)?;
            if let Some(start) = started.last()
                && let Some(before) = pending.from.clone()
                && &before != head
                && let Some((merge, _, _)) = self.repair_lineage(worktree, &before, main, head)?
            {
                let mut at = head.clone();
                loop {
                    let adopted = self.store.newest_keyed(
                        ticket.id,
                        &["worktree.moved", "wait_ci.merged_main"],
                        EventKey::Commit,
                        &at.0,
                        i64::MAX,
                    )?;
                    if adopted.is_some_and(|row| row.seq > start.seq) {
                        original_head = Some(before);
                        break;
                    }
                    if at == merge {
                        break;
                    }
                    match &self.git.parents(worktree, &at)?[..] {
                        [first, ..] => at = first.clone(),
                        _ => break,
                    }
                }
            }
        }
        let running = newest.as_ref().is_some_and(|job| job.state.is_none());
        let finished = match newest {
            _ if mechanical => None,
            Some(job)
                if job.state.is_some()
                    && !job.never_started()
                    && self.stopped_job(ticket.id, job.id)?.is_none()
                    && !(newest_blocked && original_head.is_some())
                    && !self.asked_question(job.id) =>
            {
                let retried = self.store.newest_keyed(
                    ticket.id,
                    &["job.retried"],
                    EventKey::Job,
                    job.id.0,
                    i64::MAX,
                )?;
                retried.is_none().then_some(job)
            }
            _ => None,
        };
        // A worktree made again is clean on the last real commit: the merge
        // the repair is to finish is not in it. Main is merged again, as it
        // stands now, and what comes of it is recorded in place of this
        // repair: a new `merge.repair_started`, whose job the next step
        // starts, or the merge when nothing conflicts any more.
        if pending.rerooted && finished.is_none() && !running {
            let failed = pending.failed.clone();
            let check_failed = pending.check_failed.clone();
            if !self.merge_main_before_rerun(
                ticket.id,
                Step::MergeMain,
                worktree,
                head,
                failed.clone(),
                check_failed.clone(),
            )? {
                // The head holds main already, as when the stopped job had
                // committed the merge: nothing is left to repair.
                let event = Event::MainMergedBeforeRerun {
                    commit: head.clone(),
                    failed,
                    check_failed,
                    carried: false,
                };
                self.append(ticket.id, &event)?;
            }
            return Ok(());
        }
        let (job, state, log, result) = match finished {
            Some(done) => {
                // Read again for its error output; a job no longer there
                // leaves the park its text.
                let handle = self.jobs.find(&done.key)?;
                let result = handle.and_then(|handle| self.jobs.result(&handle).ok());
                let log = done.log.unwrap_or_default();
                (done.id, done.state, log, result)
            }
            None if mechanical => {
                let (job, state, log, why) =
                    self.regenerate_merge(ticket, run, worktree, head, main, &regenerates)?;
                why_failed = why;
                (job, Some(state), log, None)
            }
            None => {
                // No job has started on this merge: a pass that stopped
                // before taking main's copy of the generated files left them
                // as conflicts, so take them again (idempotent).
                if !regenerates.is_empty() && !has_job {
                    self.git.take_main(worktree, &generated_paths)?;
                }
                let brief = self.with_answered_park(ticket.id, facts, brief)?;
                // The worktree is mid-merge, so git cannot tell the job what
                // yard's check and review records say about the original head.
                let checked = if facts.checked.as_ref() == Some(head) {
                    "The pre-merge head passed yard's check."
                } else {
                    "The pre-merge head has not passed yard's check."
                };
                let reviewed = if facts.reviewed.is_empty() {
                    "No reviews are recorded since the last review reset."
                } else {
                    "Reviews are recorded since the last review reset; do not use the unfinished-work exception."
                };
                let brief = format!("{brief}\n\n## The pre-merge branch\n\n{checked} {reviewed}");
                let brief = with_pending_diagnosis_test(brief, facts);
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
                    kind: JobKind::Fix,
                    worktree: worktree.path.clone(),
                    brief,
                    revision: ticket.revision,
                    findings: Vec::new(),
                    authors,
                    family_preference: None,
                    builder: None,
                    tier: self.tier(ticket.id, Step::MergeMain, JobKind::Fix)?,
                    repair: None,
                    check_log: None,
                    conflict: Some(MergeConflict {
                        main: main.clone(),
                        files: text.clone(),
                        generated: regenerates.clone(),
                    }),
                    merge_review: None,
                    activation: None,
                    docs: String::new(),
                    lane: Default::default(),
                    token_limit: None,
                    slot: None,
                    build_only: false,
                    failed_first: Vec::new(),
                    compare_base: false,
                };
                let (job, state, result) = loop {
                    let ran = self.run_job(Step::MergeMain, run, &spec, Some(main), true);
                    let (job, state, result, retried) = match ran {
                        // A job the host or a guard stopped judged nothing
                        // about the merge: the worktree goes back to the head
                        // before and the park ends this repair, so the unpark
                        // merges main again and sends a new job (parks.md
                        // section 2).
                        Err(Halt::Park(report))
                            if matches!(
                                report.reason,
                                ParkReason::Environment | ParkReason::Denied
                            ) =>
                        {
                            self.reset_when_saved(worktree, head)?;
                            return Err(Halt::Park(report));
                        }
                        ran => ran?,
                    };
                    if !retried {
                        break (job, state, result);
                    }
                };
                (job, Some(state), result.log.clone(), Some(result))
            }
        };
        let failed = if let Some(why) = why_failed {
            Some(why)
        } else if state != Some(JobState::Succeeded) {
            let context = match &result {
                Some(result) => self.context_seen(ticket.id, JobKind::Fix, job, result)?,
                None => None,
            };
            let seen = context.unwrap_or_else(|| "the repair job failed".to_string());
            Some(match &result {
                Some(result) => close::with_helper_error(seen, result),
                None => seen,
            })
        } else {
            // Read dirtiness now, but judge it only after validating the merge.
            // Cleanup may remove unchanged yard-owned copies, never job edits.
            let changed = self.git.changed(worktree)?;
            let mut commit = self.git.current_head(worktree)?;
            // A pass that stopped after yard's renumber commit and before
            // the record of it left that commit as the head: the job's own
            // head is judged, and renumbered again, not yard's commit read
            // as the job's (t-802).
            if commit != *head
                && let Some(job) = self.git.undo_renumber(worktree, &commit)?
            {
                commit = job;
            }
            let repair_head = original_head.as_ref().unwrap_or(head);
            let merged = self.repair_lineage(worktree, repair_head, main, &commit)?;
            // Generated files are not read as markers. A resumed merge has
            // no recorded paths, so reconstruct them without changing files.
            let markers = match &merged {
                Some((merge, _, _)) if pending.files.is_empty() => {
                    let paths = self.repair_marker_paths(worktree, merge, &text)?;
                    self.git.conflict_markers(worktree, &paths)?
                }
                _ => self.git.conflict_markers(worktree, &text)?,
            };
            match merged {
                None if changed => Some("the repair left uncommitted changes".to_string()),
                None => Some(format!(
                    "the repair made no merge commit: the head {commit} is not a merge commit \
                     of {head} and {main} or a later main, followed only by commits or \
                     merges of current main"
                )),
                Some(_) if !markers.is_empty() => Some(format!(
                    "the repair left conflict markers in {}",
                    markers.join(", ")
                )),
                Some(_)
                    if {
                        if changed {
                            self.git.set_aside_saved_copies(worktree)?;
                            self.git.changed(worktree)?
                        } else {
                            false
                        }
                    } =>
                {
                    Some("the repair left uncommitted changes".to_string())
                }
                Some((merge, merged, multiple_merges)) => {
                    // Measured on the job's merge and its commits after it,
                    // before yard's renumber of the branch's migrations
                    // amends the merge or lands on top (t-542, t-802).
                    let (head, renumbered) = self.renumber(worktree, &merge, &commit)?;
                    // The renumber is a commit or an amend in the worktree and
                    // nothing yet in the record: a failure before the record
                    // puts the job's head back, so the retry judges the job's
                    // own commits and renumbers again, the event with it.
                    let recorded = (|| -> Result<(), Halt> {
                        let resolved = if multiple_merges {
                            // A single resolution cannot describe each merge;
                            // full reviews read the finished head instead.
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
                            Some(Event::MergeResolved {
                                commit: head.clone(),
                                conflicted,
                                differs,
                                added,
                                dropped,
                                full: Some(super::super::measure::Full::MultipleMerges),
                                skipped: None,
                                merge_commit: Some(merge.clone()),
                                follow_ups: self.git.follow_up(worktree, &merge, &commit)?.commits,
                            })
                        } else {
                            self.merge_resolved_to(
                                worktree,
                                &merge,
                                &commit,
                                facts.after_clean_repeat(),
                            )?
                            .map(|resolved| resolved_at(resolved, &head))
                        };
                        let merge_commit = (merge != commit).then_some(merge);
                        let commit = head.clone();
                        let (full, skipped, follow_ups) = match &resolved {
                            Some(Event::MergeResolved {
                                full,
                                skipped,
                                follow_ups,
                                ..
                            }) => (*full, *skipped, follow_ups.clone()),
                            _ => (None, None, Vec::new()),
                        };
                        let mut repairs = facts.repairs.clone();
                        repairs.push(Repaired {
                            main: merged.clone(),
                            files: pending.files.clone(),
                            commit: commit.clone(),
                            full,
                            skipped,
                            merge_commit,
                            follow_ups,
                        });
                        // The PR opened with the ticket's body: say which review rule
                        // applied to each repaired merge. Idempotent, so a pass that
                        // dies before the event repeats it.
                        if let Some(pr) = facts.pr {
                            let note = merge_note(&repairs);
                            self.write_pr_body(ticket, pr, Some(&note))?;
                        }
                        let event = Event::MergeRepaired {
                            job,
                            commit: commit.clone(),
                            main: merged,
                            files: pending.files.clone(),
                        };
                        // The report lands in the transaction that records the repair,
                        // so a failure before it leaves the repair to judge again.
                        let report = match repairs.len().is_multiple_of(REPAIRS_REPORTED) {
                            true => Some(self.repairs_report(ticket, worktree, &repairs)?),
                            false => None,
                        };
                        self.append_merge_resolved(ticket.id, event, resolved, renumbered, report)?;
                        Ok(())
                    })();
                    if recorded.is_err() && head != commit {
                        let _ = self.git.reset(worktree, &commit);
                    }
                    return recorded;
                }
            }
        };
        let why = failed.unwrap_or_default();
        self.reset_when_saved(worktree, head)?;
        Err(Halt::Park(ParkReport {
            step: next_step(self.shape(ticket), facts),
            reason: ParkReason::MergeConflict,
            seen: format!(
                "merging main {main} conflicts in {}, and {why}",
                pending.files.join(", ")
            ),
            logs: result.map_or_else(|| vec![log], |result| park_logs(JobKind::Fix, &result)),
        }))
    }

    /// The workflow paths the ticket's last held push changes.
    pub(super) fn held_paths(&self, ticket: TicketId) -> Result<Vec<String>, StoreError> {
        let held = self
            .store
            .last_event_named(ticket, crate::store::PUSH_HELD)?;
        Ok(held
            .as_ref()
            .and_then(|payload| payload["paths"].as_array())
            .map(|paths| {
                paths
                    .iter()
                    .filter_map(|path| path.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default())
    }

    /// `brief` with, for a repair a ruling started (`facts.answering`), the
    /// park that ruling released, by its `seq`, and the ruling's text.
    pub(super) fn with_answered_park(
        &self,
        ticket: TicketId,
        facts: &Facts,
        brief: String,
    ) -> Result<String, StoreError> {
        match &facts.answering {
            Some(ruling) => answered_park(self.store, ticket, ruling, brief),
            None => Ok(brief),
        }
    }

    /// Put the worktree back at `head`, but only once what the job left in it
    /// is on `refs/yard/wip/`: the job's own save may have failed (a push the
    /// remote refused), and `reset --hard` would then discard the repair's
    /// tracked work with no copy. The save is tried again here; when it fails
    /// again the worktree stays as the job left it, and the `wip.failed` the
    /// job's save recorded tells the taker so.
    pub(super) fn reset_when_saved(
        &self,
        worktree: &Worktree,
        head: &CommitSha,
    ) -> Result<(), PortError> {
        match self.git.save_wip(worktree) {
            Ok(_) => self.git.reset(worktree, head),
            Err(_) => Ok(()),
        }
    }

    /// A ticket's every [`REPAIRS_REPORTED`]th repaired merge: the notice to
    /// the role that takes `merge_conflict` parks, written in no thread and
    /// waking that role like a stop's notice ([`crate::store::Store::yardd_notice`]),
    /// with the count, the size of the branch's diff against main and the
    /// files each repair met. It stops nothing: whether to split the branch
    /// is that role's call.
    pub(super) fn repairs_report(
        &self,
        ticket: &Ticket,
        worktree: &Worktree,
        repairs: &[Repaired],
    ) -> Result<NewPost, ConductorError> {
        let stat = self.git.diff_stat(worktree)?;
        let mut body = format!(
            "{} has had {} conflicts with main repaired\n\nIts diff against main: {stat}. The \
             files that conflicted, per repair:\n",
            ticket.id,
            repairs.len()
        );
        for (n, repair) in repairs.iter().enumerate() {
            body.push_str(&format!(
                "\n{}. main {}: {}",
                n + 1,
                repair.main,
                repair.files.join(", ")
            ));
        }
        body.push_str(
            "\n\nNothing is stopped. A wide branch that keeps conflicting may be one to split.",
        );
        // The title last and whole (console-api.md, "A stop's notice").
        body.push_str(&format!(
            "\n\nTicket: {}",
            ticket.title.replace(['\r', '\n'], " ").trim()
        ));
        Ok(NewPost {
            sender: REPORT_SENDER.to_string(),
            addressee: Some(self.store.park_taker("merge_conflict", ticket.id)?),
            kind: PostKind::Post,
            ticket: Some(ticket.id),
            reply_to: None,
            body,
        })
    }

    /// Main of the ticket's repo when it is red: its head and the names of
    /// its failed checks among the repo's `main_checks`, which default to
    /// its `required_checks` (all checks when both are empty;
    /// `docs/design/repos.md`, section 4), each once. `None` while main is
    /// green. While GitHub reports it pending, a counted check that has
    /// failed already makes it red here, as it does for the dispatcher;
    /// with none, `None`.
    pub(super) fn red_main(&self, ticket: &Ticket) -> Result<Option<RedMain>, PortError> {
        Ok(self.main_read(ticket)?.0)
    }

    /// The newest finished push runs of main that failed a counted check,
    /// with those checks only: what a local check is compared with in a repo
    /// where a red main holds no merge, since merges go on there and the head
    /// seldom finishes its runs (order.md, "Which run decides main"). The
    /// dispatcher's read is reused. `None` where a red main holds merges, or
    /// none has been read yet: the head decides.
    pub(super) fn finished_red(
        &self,
        ticket: &Ticket,
    ) -> Result<Option<Vec<FinishedMainRun>>, PortError> {
        let settings = self.settings();
        if settings.red_main_holds_merges() {
            return Ok(None);
        }
        let github = self.code_host.for_ticket(ticket.id);
        let Some(mut runs) = github.last_finished_run(&ticket.repo)? else {
            return Ok(None);
        };
        let (main_checks, required_checks) = (settings.main_checks(), settings.required_checks());
        let named = crate::ports::github::main_counted(&main_checks, &required_checks);
        for run in &mut runs {
            run.failed
                .retain(|check| named.is_empty() || named.contains(&check.name));
        }
        runs.retain(|run| !run.failed.is_empty());
        Ok(Some(runs))
    }

    /// [`Self::main_read`] as a local check's failure and its wait see main:
    /// by [`Self::finished_red`] where that applies, else by the head.
    pub(super) fn local_main_read(
        &self,
        ticket: &Ticket,
    ) -> Result<(Option<RedMain>, bool), PortError> {
        let Some(runs) = self.finished_red(ticket)? else {
            return self.main_read(ticket);
        };
        let mut failed: Vec<String> = Vec::new();
        for check in runs.iter().flat_map(|run| &run.failed) {
            if !failed.contains(&check.name) {
                failed.push(check.name.clone());
            }
        }
        let red = runs.first().map(|run| RedMain {
            commit: Some(run.commit.clone()),
            failed,
        });
        Ok((red, false))
    }

    /// The counted checks [`Self::finished_red`]'s runs failed, each with the
    /// commit and the tests its log names. The adapter reads a run's logs
    /// once. `None` where the head decides.
    pub(super) fn finished_failures(
        &self,
        ticket: &Ticket,
    ) -> Result<Option<Vec<FinishedFailure>>, PortError> {
        let Some(runs) = self.finished_red(ticket)? else {
            return Ok(None);
        };
        let pattern = self
            .settings()
            .failed_test_pattern()
            .as_ref()
            .and_then(|patterns| patterns.compile().ok());
        let github = self.code_host.for_ticket(ticket.id);
        let mut failures = Vec::new();
        for run in runs {
            let attempt = run.failed.iter().find_map(|check| check.run);
            let logs = match attempt {
                Some(at) => {
                    github.finished_run_logs(&ticket.repo, &run.commit, at.run, at.attempt)?
                }
                None => Vec::new(),
            };
            for check in run.failed {
                let tests = logs
                    .iter()
                    .filter(|log| log.job == check.name)
                    .flat_map(|log| {
                        crate::ports::github::log_failed_tests(pattern.as_ref(), &log.log)
                    })
                    .collect();
                failures.push(FinishedFailure {
                    commit: run.commit.clone(),
                    check: check.name,
                    tests,
                });
            }
        }
        Ok(Some(failures))
    }

    /// The finished failures and main head at the start of a wait. Old
    /// events without a snapshot continue to use the previous wait rule.
    fn main_red_snapshot(&self, ticket: &Ticket) -> Result<Option<MainRedSnapshot>, PortError> {
        let Some(runs) = self.finished_red(ticket)? else {
            return Ok(None);
        };
        let reading = self.main_state(ticket)?;
        let head = reading.head;
        let green = reading.ci == BaseCi::Green;
        let mut runs: Vec<_> = runs
            .into_iter()
            .map(|run| {
                let mut attempts: Vec<_> =
                    run.failed.iter().filter_map(|check| check.run).collect();
                attempts.sort_by_key(|at| (at.run, at.attempt));
                attempts.dedup();
                (run.commit, run.run, attempts)
            })
            .collect();
        runs.sort_by(|a, b| a.0.0.cmp(&b.0.0).then(a.1.cmp(&b.1)));
        Ok(Some(MainRedSnapshot { head, green, runs }))
    }

    /// The `check.main_red` of a check on `commit` that failed `tests`.
    pub(super) fn check_main_red(
        &self,
        ticket: &Ticket,
        job: JobId,
        commit: CommitSha,
        what: String,
        tests: Vec<String>,
    ) -> Result<Event, PortError> {
        let failures = self.finished_failures(ticket)?.unwrap_or_default();
        let names = |named: bool| {
            let mut checks: Vec<String> = failures
                .iter()
                .filter(|f| !named || f.tests.iter().any(|test| tests.contains(test)))
                .map(|f| f.check.clone())
                .collect();
            checks.sort();
            checks.dedup();
            checks
        };
        let mut checks = names(true);
        if checks.is_empty() {
            checks = names(false);
        }
        Ok(Event::CheckMainRed {
            job,
            commit,
            what,
            tests,
            checks,
            snapshot: self.main_red_snapshot(ticket)?,
        })
    }

    /// Whether a `main_red` wait of a failed local check goes on. Where the
    /// head decides, as [`Self::main_read`] reads it. By finished runs, only
    /// while one still fails a test waited for, or fails a waited check with
    /// no test to tell by: other failures on main do not hold the ticket.
    pub(super) fn main_red_wait(
        &self,
        ticket: &Ticket,
        facts: &Facts,
    ) -> Result<Option<String>, PortError> {
        let Some(mut failures) = self.finished_failures(ticket)? else {
            let (red, running) = self.main_read(ticket)?;
            return Ok(match red {
                Some(red) => Some(red.what()),
                None => running.then(|| "the checks still running on main".to_string()),
            });
        };
        let original = failures.clone();
        let (tests, checks) = (&facts.main_red_tests, &facts.main_red_checks);
        failures.retain(|f| {
            f.tests.iter().any(|test| tests.contains(test))
                || ((checks.is_empty() || checks.contains(&f.check))
                    && (tests.is_empty() || f.tests.is_empty()))
        });
        if failures.is_empty() && !original.is_empty() {
            let unchanged = match (&facts.main_red_snapshot, self.main_red_snapshot(ticket)?) {
                (Some(before), Some(now)) => {
                    before.head == now.head
                        && before.runs == now.runs
                        && (before.green || !now.green)
                }
                _ => false,
            };
            if unchanged {
                failures = original;
            }
        }
        let Some(first) = failures.first() else {
            return Ok(None);
        };
        let mut failed: Vec<String> = Vec::new();
        for failure in &failures {
            if !failed.contains(&failure.check) {
                failed.push(failure.check.clone());
            }
        }
        let red = RedMain {
            commit: Some(first.commit.clone()),
            failed,
        };
        Ok(Some(red.what()))
    }

    /// Whether the ticket was placed at a job node a failed check's repair
    /// answers, its repair or its build, and no repair has ended since.
    fn placed_repair_owed(&self, ticket: &Ticket, facts: &Facts) -> bool {
        use crate::conductor::pipeline::{Brief, NodeType};
        let nodes = &self.shape(ticket).pipeline.nodes;
        let placed = nodes
            .iter()
            .find(|node| facts.placed.as_ref() == Some(&node.name));
        !facts.placed_repaired
            && placed.is_some_and(|node| {
                matches!(node.kind, NodeType::Job(Brief::Repair | Brief::Build))
            })
    }

    /// The newest job from before the ticket's last placement, `JobId(0)` with
    /// none. A placement recorded without its `after_job` counts the jobs
    /// started up to its time.
    pub(super) fn placed_after(&self, ticket: TicketId, facts: &Facts) -> Result<JobId, Halt> {
        if let Some(job) = facts.placed_after {
            return Ok(job);
        }
        let names = ["ticket.placed"];
        let placed = self.store.newest_named(ticket, &names, i64::MAX)?;
        let Some(placed) = placed.last() else {
            return Ok(JobId(0));
        };
        let jobs = self.store.jobs(ticket)?;
        let before = jobs.iter().filter(|job| job.started_at <= placed.at);
        Ok(before.map(|job| job.id).max().unwrap_or(JobId(0)))
    }

    /// [`Self::red_main`], and whether main is still running checks with no
    /// failed check read on it: only then has a pending main not shown the
    /// failure gone. With a failed check read and none counted, a running
    /// check outside or not yet failed does not hold a wait (repos.md
    /// section 4: a check still running is not red, and nor is one outside
    /// the list).
    pub(super) fn main_read(&self, ticket: &Ticket) -> Result<(Option<RedMain>, bool), PortError> {
        let reading = self.main_state(ticket)?;
        let ci = reading.ci;
        if ci == BaseCi::Green {
            return Ok((None, false));
        }
        let settings = self.settings();
        let (main_checks, required_checks) = (settings.main_checks(), settings.required_checks());
        let named = crate::ports::github::main_counted(&main_checks, &required_checks);
        let all = reading.failed;
        let mut failed: Vec<String> = Vec::new();
        for check in &all {
            let counted = named.is_empty() || named.contains(&check.name);
            if counted && !failed.contains(&check.name) {
                failed.push(check.name.clone());
            }
        }
        // Red only by a counted check: one failed outside the list does not
        // make main red. An adapter that lists no failed check cannot say,
        // so a red read stands, unless GitHub says checks are still running.
        let outside_only = !named.is_empty() && !all.is_empty();
        if failed.is_empty() && (ci == BaseCi::Pending || outside_only) {
            let running = ci == BaseCi::Pending && all.is_empty();
            return Ok((None, running));
        }
        let commit = reading.head;
        Ok((Some(RedMain { commit, failed }), false))
    }

    /// Main of `ticket`'s repo, at most 60 s old, shared between passes.
    /// Not for a read that decides a merge.
    fn main_state(&self, ticket: &Ticket) -> Result<BaseReading, PortError> {
        let github = self.code_host.for_ticket(ticket.id);
        main_state_cache::read(&github, &ticket.repo, &|| self.store.monotonic())
    }

    /// Main's newest red commit behind a head that is still running its push
    /// run, with the counted checks that failed on it: the commits are read
    /// newest first, a commit still running is passed over, and the first one
    /// that has finished decides, so a green one means main is not red.
    /// `None` when none is red within [`crate::dispatcher::GREEN_LOOKBACK`] commits or the
    /// adapter cannot list them (order.md section 4).
    pub(super) fn newest_red_main(&self, ticket: &Ticket) -> Result<Option<RedMain>, PortError> {
        let github = self.code_host.for_ticket(ticket.id);
        let settings = self.settings();
        let (main_checks, required_checks) = (settings.main_checks(), settings.required_checks());
        let named = crate::ports::github::main_counted(&main_checks, &required_checks);
        let commits = match github.base_commits(&ticket.repo, crate::dispatcher::GREEN_LOOKBACK) {
            Ok(commits) => commits,
            Err(PortError::NotImplemented { .. }) => return Ok(None),
            Err(error) => return Err(error),
        };
        for commit in commits {
            match github.commit_main_state(&ticket.repo, &commit.0, named)? {
                BaseCi::Pending => continue,
                BaseCi::Green => return Ok(None),
                BaseCi::Red => {}
            }
            let mut failed: Vec<String> = Vec::new();
            for check in github.commit_failed(&ticket.repo, &commit.0)? {
                let counted = named.is_empty() || named.contains(&check.name);
                if counted && !failed.contains(&check.name) {
                    failed.push(check.name);
                }
            }
            return Ok((!failed.is_empty()).then_some(RedMain {
                commit: Some(commit),
                failed,
            }));
        }
        Ok(None)
    }

    /// The `seen` of a park on a failed check. A check killed at its
    /// timeout says so, with the seconds and the tests still running then,
    /// so the reader knows it is a hang and not a test failing; `repaired`:
    /// it came after the check's repair.
    pub(super) fn check_failed_seen(&self, output: &JobOutput, repaired: bool) -> String {
        let JobOutput::Check { exit, running, .. } = output else {
            return format!("the {} job failed", JobKind::Check);
        };
        if CheckEnd::of(exit) != CheckEnd::TimedOut {
            return format!("the {} job failed", JobKind::Check);
        }
        let (again, after) = match repaired {
            true => (" again", " after the repair"),
            false => ("", ""),
        };
        let running = match running.is_empty() {
            true => "no test named as still running".to_string(),
            false => {
                let names: Vec<_> = running.iter().map(|test| format!("`{test}`")).collect();
                format!("still running: {}", names.join(", "))
            }
        };
        format!(
            "the local check timed out{again} at {} s (check_timeout_secs){after}; {running}",
            self.settings().check_timeout().as_secs()
        )
    }

    /// The local check failed. When every test it names fails on the base
    /// too and CI on the base is green, the host is at fault: file a host
    /// ticket per test and record the check as done in one transaction, and
    /// go on, since CI is the merge gate. Otherwise park.
    pub(super) fn host_failure(
        &self,
        ticket: &Ticket,
        job: JobId,
        commit: CommitSha,
        result: JobResult,
        repaired: bool,
    ) -> Result<(), Halt> {
        // Every suspect fails on the base too, or the base run was killed at
        // its own timeout: the failure is the base's, and its own named tests
        // (none: the check timing out) are the ones filed.
        let suspects = suspects(&result.output);
        let host = match &result.output {
            JobOutput::Check {
                failed_on_base,
                base_timed_out,
                ..
            } if !suspects.is_empty()
                && (suspects.iter().all(|test| failed_on_base.contains(test))
                    || *base_timed_out) =>
            {
                (self.main_state(ticket)?.ci == BaseCi::Green).then_some(failed_on_base)
            }
            _ => None,
        };
        let Some(failed) = host else {
            return Err(Halt::Park(ParkReport {
                step: Step::Check,
                reason: ParkReason::JobFailed,
                seen: self.check_failed_seen(&result.output, repaired),
                logs: vec![result.log],
            }));
        };
        let file: Vec<_> = match failed.is_empty() {
            // The base run of the suspects was killed at base_timeout_secs
            // and named no test: one ticket for the check timing out.
            true => {
                let body = format!(
                    "The local check of {} at {commit} timed out, and its rerun on the \
                     base commit of {} was killed at base_timeout_secs too, naming no \
                     test, while CI on the base is green, so the host is at fault. \
                     The lane went on; CI is the merge gate. Log: {}",
                    ticket.id,
                    suspects
                        .iter()
                        .map(|test| format!("`{test}`"))
                        .collect::<Vec<_>>()
                        .join(", "),
                    result.log
                );
                let title = "Host times out the local check on the base".to_string();
                vec![("check timeout".to_string(), filed(ticket, title, body))]
            }
            false => failed
                .iter()
                .map(|test| {
                    let body = format!(
                        "`{test}` fails the local check of {} at {commit} and on the base \
                     commit, while CI on the base is green, so the host is at fault. \
                     The lane went on; CI is the merge gate. Log: {}",
                        ticket.id, result.log
                    );
                    (
                        test.clone(),
                        filed(ticket, format!("Host fails test: {test}"), body),
                    )
                })
                .collect(),
        };
        let then = [row(&Event::Checked {
            job,
            commit,
            receipt: None,
        })?];
        self.store
            .file_once(self.held(ticket.id), "host.filed", &file, &then)?;
        Ok(())
    }
}
