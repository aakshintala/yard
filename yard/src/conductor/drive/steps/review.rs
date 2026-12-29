//! Review step arms and their exclusive helpers.
//!
//! Edit this module for review step behavior.

use super::*;
use crate::config::ReviewFamily;

impl Conductor<'_> {
    /// [`Self::step`]'s `Review` arm, in its own frame (t-470).
    pub(in crate::conductor::drive) fn review_step(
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

    /// The `second_review` node's review: a code review by a model family
    /// none of the ticket's build, fix and first review jobs used, of a head
    /// that touches the repo's `second_review` paths. With no family left
    /// it waits as a second review does, until `role` approves.
    pub(in crate::conductor::drive) fn second_review_step(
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
}
