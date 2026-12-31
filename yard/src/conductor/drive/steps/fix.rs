//! Fix and verify step arms and their exclusive helpers.
//!
//! Edit this module for fix and verify step behavior.

use super::*;

impl Conductor<'_> {
    /// [`Self::step`]'s `Fix` arm, in its own frame (t-470).
    pub(in crate::conductor::drive) fn fix_step(
        &self,
        at: StepRun<'_>,
        brief: String,
    ) -> Result<(), Halt> {
        let StepRun { ticket, facts, .. } = at;
        let unreproduced = matches!(facts.verdict, Some(Diagnosis::Unreproduced { .. }));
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
            let brief = match self.ci_platform(ticket, &failed)? {
                Some(section) => format!("{brief}\n\n{section}"),
                None => brief,
            };
            let brief = match unreproduced {
                true => format!("{brief}\n\n## Failing test\n\n{UNREPRODUCED_KEEP}"),
                false => brief,
            };
            return self.fix_ci_step(at, brief, failure);
        }
        let worktree = need(&facts.worktree, "a worktree")?;
        // An existing first commit cannot be changed. Ask only while the
        // author can still save the test first; CI judges the commit itself.
        let brief = if (bug_ticket(ticket) || unreproduced)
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
        } else if unreproduced {
            format!("{brief}\n\n## Failing test\n\n{UNREPRODUCED_KEEP}")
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
                        let brief = match self.ci_platform(ticket, &failed)? {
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
                        let brief = match self.ci_platform(ticket, &failed)? {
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
    pub(in crate::conductor::drive) fn verify_step(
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
