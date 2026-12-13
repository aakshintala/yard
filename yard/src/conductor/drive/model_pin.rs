//! A role's pin of a step to one entry of its list (`yard unpark --model`,
//! `docs/design/models.md` section 3).

use super::{Conductor, Halt, JobKind, JobSpec, RunId, Step};
use crate::ports::job_runner::QuotaView;

impl Conductor<'_> {
    /// Fill in what `spec`'s pick reads: the build's family a fix prefers,
    /// the docs, the quota view and the retry chain, the node's model list
    /// and a role's pin on it. Out of line to keep `run_job`'s frame under
    /// the stack lint.
    #[inline(never)]
    pub(super) fn fill_pick(&self, spec: &mut JobSpec, step: Step, run: RunId) -> Result<(), Halt> {
        let kind = spec.kind;
        // A fix prefers the family of the ticket's build.
        if kind == JobKind::Fix {
            spec.builder = self.store.build_family(spec.ticket)?;
        }
        if kind != JobKind::Check {
            spec.docs = self.docs(spec.ticket, kind)?;
            spec.quota = self.store.quota_view()?;
            (spec.quota.tried, spec.quota.same) = self.retry_chain(spec.ticket, run, kind)?;
        }
        // The model list a job node of the pipeline names.
        spec.models = self.node_models(spec, step)?;
        // The pin a role set on that list. The runner takes the pinned
        // entry alone while one of the list's tiers holds it; a pin config
        // no longer lists is no pin there, and the job walks the list.
        let list = spec.models.unwrap_or(kind);
        spec.quota.pin = self.store.model_pin(spec.ticket, list)?.map(Box::new);
        Ok(())
    }
}

/// The role that pinned the step to `model`, when the job picked it on
/// that pin: what `job.model_picked` records as `chosen_by`.
pub(super) fn chosen_by(quota: &QuotaView, model: &str) -> Option<String> {
    let pin = quota.pin.as_ref()?;
    (pin.model == model).then(|| pin.by.clone())
}

/// A quota wait's reasons, naming the pinned entry when a role pinned the
/// step: the job waits for that entry and takes no other (D-185-1).
pub(super) fn pinned_why(quota: &QuotaView, mut out: Vec<String>) -> Vec<String> {
    if let Some(pin) = &quota.pin {
        out.push(format!("{} pinned the step to {}", pin.by, pin.model));
    }
    out
}
