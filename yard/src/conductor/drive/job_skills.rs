//! The skills a job starts with (`docs/design/skills.md`).
//!
//! Holds: which node's names a job takes, the pin of the pack version it
//! started on, and the alert for a name the pack does not hold. Edit it for:
//! which jobs take skills. What a brief says of them is
//! `ports/job_runner/live/record.rs`.

use super::*;
use crate::skills::{Pack, Pin};

impl Conductor<'_> {
    /// `started` with the skills its node names. A job that resumes another
    /// of the same node keeps that job's pin, so it reads the same version.
    pub(super) fn with_skills(
        &self,
        step: Step,
        job: &crate::store::Job,
        mut started: Box<JobSpec>,
        member: Option<&str>,
    ) -> Result<Box<JobSpec>, Halt> {
        let Some(pack) = Pack::of(&self.config) else {
            return Ok(started);
        };
        let ticket = self.store.ticket(started.ticket)?;
        let shape = self.shape(&ticket);
        let pipeline = shape.pipeline;
        let facts = self.folded(ticket.id)?;
        let name = match started.kind {
            JobKind::Review | JobKind::Behaviour | JobKind::Verify => {
                Some(member.map(str::to_string).unwrap_or_else(|| {
                    pipeline.reviewer_node(shape, &facts, started.kind == JobKind::Behaviour)
                }))
            }
            _ => {
                let brief = match super::forms::author_node(&started) {
                    Some("build") => Some(Brief::Build),
                    Some("fix") => Some(Brief::Fix),
                    Some("repair") => Some(Brief::Repair),
                    Some("diagnose") => Some(Brief::Diagnose),
                    Some("questions") => Some(Brief::Questions),
                    Some("plan") => Some(Brief::Plan),
                    Some("plan-verify") => Some(Brief::PlanVerify),
                    _ => None,
                };
                brief.and_then(|brief| {
                    let runs = |node: &&Node| {
                        node.kind == NodeType::Job(brief)
                            || (brief == Brief::Fix && node.kind == NodeType::Job(Brief::FixCi))
                    };
                    pipeline
                        .job_due(shape, &facts, step)
                        .filter(runs)
                        .or_else(|| pipeline.nodes.iter().find(runs))
                        .map(|node| node.name.clone())
                })
            }
        };
        let Some(node) = name.and_then(|name| pipeline.nodes.iter().find(|node| node.name == name))
        else {
            return Ok(started);
        };
        let prior = match &started.lane.resume {
            Some(from) => self
                .store
                .job_skills(from)?
                .filter(|pin| pin.node == node.name),
            None => None,
        };
        let held = prior.is_some();
        // A job a dead pass pinned keeps what it was pinned to.
        let pin = match self.store.job_skills(&job.key)?.or(prior) {
            Some(pin) => pin,
            None if node.skills.is_empty() => return Ok(started),
            None => {
                let index = pack.state().index;
                let (pin, missing) = Pin::of(&node.name, &node.skills, index.as_ref());
                self.alert_missing_skills(&ticket, &pipeline.name, &node.name, &missing)?;
                pin
            }
        };
        self.store.set_job_skills(job.id, &pin)?;
        started.lane.skills = pack.text(&pin);
        started.lane.skills.held = held;
        Ok(started)
    }

    /// Tell the repo's role of each name the pack does not hold, once a key.
    fn alert_missing_skills(
        &self,
        ticket: &Ticket,
        pipeline: &str,
        node: &str,
        missing: &[String],
    ) -> Result<(), StoreError> {
        let role = self
            .config
            .repo_role(&ticket.repo)
            .unwrap_or_else(|| self.config.triage());
        for name in missing {
            let key = format!("pipeline.{pipeline}.{node}.skills.{name}");
            let body = format!(
                "A job started without a skill its node names\n\n`{key}` names a skill the \
                 pack does not hold.\nJobs start without it. `yard skill list` shows what the \
                 pack holds."
            );
            self.store.alert_once(role, Some(ticket.id), &key, &body)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
