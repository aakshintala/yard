//! Step arms for reviews, fix and verify, and helpers shared across step groups.
//!
//! Edit this module for those steps and shared helpers.

mod build;
mod check;

use super::*;
use crate::config::ReviewFamily;

impl Conductor<'_> {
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
            skipped: None,
            merge_commit: Some(merge.clone()),
            follow_ups: self.git.follow_up(worktree, &merge, &saved)?.commits,
        };
        let files: Vec<String> = start.payload["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|file| file.as_str().map(str::to_owned))
            .collect();
        let files = self.repair_marker_paths(worktree, &merge, &files)?;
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
                "`git diff {base}..{commit}`: the check repair or CI fix and any repair of it. The section \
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
                 else `new` takes on a check repair or CI fix's lines, deleted ones included."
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
