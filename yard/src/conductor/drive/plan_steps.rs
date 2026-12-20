//! The plan and plan verify steps: a plan job writes the ticket's plan and
//! posts it on the ticket; a plan verify job reads it against the ticket and
//! the docs on a family other than the planner's (pipeline.md section 1,
//! models.md section 3).

use super::*;

impl Conductor<'_> {
    /// [`Self::step`]'s `Plan` arm. A plan after a plan verify's findings
    /// revises the newest plan with them.
    pub(super) fn plan_step(&self, at: StepRun<'_>, brief: String) -> Result<(), Halt> {
        let StepRun {
            step,
            ticket,
            facts,
            ..
        } = at;
        let worktree = need(&facts.worktree, "a worktree")?;
        let brief = with_plan_findings(brief, facts);
        let (job, result) = self.step_job(at, JobKind::Plan, worktree, brief, Vec::new(), None)?;
        let JobOutput::Plan { plan } = result.output else {
            return Err(unusable(step, JobKind::Plan, result));
        };
        let note = format!("{} {}: the plan\n\n{plan}", ticket.id, ticket.title);
        let planned = Event::Planned {
            job,
            plan,
            node: self.job_node(ticket, facts, step, Brief::Plan),
        };
        let rows = vec![planned.to_record().map_err(StoreError::Json)?];
        self.store
            .append_held_noting(self.held(ticket.id), &rows, Some(&note))?;
        Ok(())
    }

    /// [`Self::step`]'s `PlanVerify` arm: the job may not run on a family a
    /// plan job of the ticket ran on, unless its list reaches its last
    /// entry, the fallback.
    pub(super) fn plan_verify_step(&self, at: StepRun<'_>, brief: String) -> Result<(), Halt> {
        let StepRun {
            step,
            ticket,
            facts,
            ..
        } = at;
        let worktree = need(&facts.worktree, "a worktree")?;
        let brief = with_plan(brief, facts);
        let mut spec = self.step_spec(at, JobKind::PlanVerify, worktree, brief, Vec::new())?;
        spec.authors = self.store.planner_families(ticket.id)?;
        let (job, result) = self.job(step, at.run, &spec, None)?;
        let JobOutput::PlanVerify { findings } = result.output else {
            return Err(unusable(step, JobKind::PlanVerify, result));
        };
        let verified = Event::PlanVerified {
            job,
            findings,
            node: self.job_node(ticket, facts, step, Brief::PlanVerify),
        };
        Ok(self.append(ticket.id, &verified)?)
    }
}

/// A brief with the newest plan under its own heading; the brief alone when
/// no plan ran.
pub(super) fn with_plan(brief: String, facts: &Facts) -> String {
    match &facts.plan {
        Some(plan) => format!("{brief}\n\n## Plan\n\n{}", plan.trim_end()),
        None => brief,
    }
}

/// A plan's brief: after a plan verify's findings, the newest plan and the
/// findings it must answer.
fn with_plan_findings(brief: String, facts: &Facts) -> String {
    if facts.plan_findings.is_empty() {
        return brief;
    }
    let findings: Vec<String> = facts
        .plan_findings
        .iter()
        .map(|finding| format!("- {finding}"))
        .collect();
    format!(
        "{}\n\n## Plan verify findings\n\nThe plan verify sent the plan back. Revise the plan \
         above so it answers each:\n\n{}",
        with_plan(brief, facts),
        findings.join("\n")
    )
}
