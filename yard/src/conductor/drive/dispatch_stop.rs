//! The dispatch stop's bookkeeping for the conductor: which jobs failed before
//! any model turn, and the step each is counted under (models.md, amendment
//! 2026-12-11).

use std::fs::File;

use super::{
    Conductor, Facts, Halt, JobId, JobKind, JobResult, JobSpec, JobState, Pipeline, ReviewKind,
    SECOND_REVIEW, Step, StoreError, Wait, author_node, is_reviewer, never_reached_model,
};

impl Conductor<'_> {
    /// The error of a job that failed before any model turn, or `None` for
    /// one that did not fail, was cut short, reached a model, or left no
    /// error to compare. A job reached a model when its tokens or usage say
    /// so; a text whose first line a rule of [`NEVER_REACHED_MODEL`] knows is
    /// one that did not, whatever it reports. The error is the job's text,
    /// else the harness's own error output (`result.errors`), where a
    /// harness that does not start leaves its message.
    pub(super) fn instant_error(
        &self,
        state: JobState,
        no_result: bool,
        result: &JobResult,
    ) -> Option<String> {
        if state != JobState::Failed || no_result || result.cut {
            return None;
        }
        let text = read_capped(&result.log);
        let errors = result
            .errors
            .as_deref()
            .map(read_capped)
            .unwrap_or_default();
        let used = reached_model(result);
        let known = never_reached_model(state, &text).is_some();
        let error = match text.trim().is_empty() {
            false => text,
            true => errors,
        };
        ((known || !used) && !error.trim().is_empty()).then_some(error)
    }

    /// The host a `kind` job runs on: the review worker for a review,
    /// behaviour or verify that review trust sends there, else this host.
    /// With `job`, one that has run: where yardd marked its launch as sent.
    /// With none, one about to start: where the runner routes it now.
    pub(super) fn exec_host(
        &self,
        kind: JobKind,
        job: Option<JobId>,
    ) -> Result<String, StoreError> {
        let routed = match job {
            Some(job) => is_reviewer(kind) && self.store.job_to_review_worker(job)?,
            None => self.jobs.recorded_by(kind).is_some(),
        };
        Ok(match routed {
            true => crate::store::REVIEW_WORKER.to_string(),
            false => self.config.host.clone(),
        })
    }

    /// The pipeline node whose step a job of `spec` belongs to: an author's
    /// own (`repair` and `merge` apart from `build` and `fix`), else its
    /// review node, a verify's being the node it closes the findings of. A
    /// review is the second review's when `review_step` would run it as that:
    /// the first reviews are done, and the second review is due and not yet
    /// recorded; else it is the code review's.
    pub(super) fn stop_node(&self, spec: &JobSpec) -> Result<String, Halt> {
        Ok(match (author_node(spec), spec.kind) {
            (Some(node), _) => node.to_string(),
            (None, JobKind::Review) => {
                let ticket = self.store.ticket(spec.ticket)?;
                let facts = Facts::fold(&self.events(spec.ticket)?);
                let shape = self.shape(&ticket);
                match shape.pipeline.review_due(shape, &facts) {
                    Some(node) => node.name.clone(),
                    None if !facts.resolution.is_empty() => {
                        shape.pipeline.review_node(ReviewKind::Merge).to_string()
                    }
                    None if facts.second_review_runs()
                        && !facts
                            .reviewed_nodes
                            .iter()
                            .any(|node| node == SECOND_REVIEW) =>
                    {
                        SECOND_REVIEW.to_string()
                    }
                    None => "code_review".to_string(),
                }
            }
            (None, JobKind::Behaviour) => "behaviour_review".to_string(),
            (None, JobKind::Verify) => Pipeline::default_pipeline()
                .verify_node(&Facts::fold(&self.events(spec.ticket)?))
                .to_string(),
            (None, kind) => kind.to_string(),
        })
    }

    /// The step of `job` (`host`, `node`, `model`) a dispatch stop counts
    /// it under; `None` for a check, or a job that picked no model.
    fn dispatch_step(
        &self,
        spec: &JobSpec,
        job: JobId,
        ended: bool,
    ) -> Result<Option<(String, String, String)>, Halt> {
        if spec.kind == JobKind::Check {
            return Ok(None);
        }
        let model = self
            .store
            .jobs(spec.ticket)?
            .into_iter()
            .find(|row| row.id == job)
            .and_then(|row| row.model);
        let Some(model) = model else {
            return Ok(None);
        };
        let host = self.exec_host(spec.kind, ended.then_some(job))?;
        Ok(Some((host, self.stop_node(spec)?, model)))
    }

    /// Count `job`, which failed before any model turn with `error`, toward
    /// a dispatch stop of its step (`docs/design/models.md`, amendment
    /// 2026-12-11). `ended`: it ran, as against a start that was refused.
    pub(super) fn dispatch_failed(
        &self,
        step: Step,
        spec: &JobSpec,
        job: JobId,
        ended: bool,
        error: &str,
    ) -> Result<Counted, Halt> {
        let Some((host, node, model)) = self.dispatch_step(spec, job, ended)? else {
            return Ok(Counted::No);
        };
        let after = self.config().dispatch_stop_after;
        let stop = self
            .store
            .dispatch_failed(&host, &node, &model, job, error, after)?;
        Ok(match stop {
            Some(stop) => Counted::Stopped(Halt::Wait(
                step,
                Wait::DispatchStopped(spec.kind, vec![stop.why()]),
            )),
            None => Counted::Yes,
        })
    }

    /// `job` went past a model turn: the run of instant failures of its
    /// step ends.
    pub(super) fn dispatch_went_on(
        &self,
        spec: &JobSpec,
        job: JobId,
        ended: bool,
    ) -> Result<(), Halt> {
        if let Some((host, node, model)) = self.dispatch_step(spec, job, ended)? {
            self.store.dispatch_went_on(&host, &node, &model)?;
        }
        Ok(())
    }
}

/// Whether `result`'s tokens or usage say its job reached a model.
pub(super) fn reached_model(result: &JobResult) -> bool {
    let usage = &result.usage;
    result.tokens.unwrap_or(0) > 0
        || [
            usage.input_tokens,
            usage.output_tokens,
            usage.cache_read_tokens,
            usage.cache_write_tokens,
        ]
        .iter()
        .any(|count| count.unwrap_or(0) > 0)
}

/// What counting a failure toward a dispatch stop did.
pub(super) enum Counted {
    /// The job's step is not counted (a check, or a job with no model).
    No,
    Yes,
    /// The failure stopped the step: the wait to halt on.
    Stopped(Halt),
}

/// How much of a failed job's text or error output is read for its error.
const ERROR_READ: u64 = 64 * 1024;

/// The first [`ERROR_READ`] bytes of the file at `path`, lossily decoded;
/// empty when it cannot be read.
fn read_capped(path: &str) -> String {
    use std::io::Read;
    let mut bytes = Vec::new();
    if let Ok(file) = File::open(path) {
        let _ = file.take(ERROR_READ).read_to_end(&mut bytes);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
