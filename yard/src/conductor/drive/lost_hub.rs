//! A reviewer or verify job that lost Fiber's hub: how its ending is told
//! from another with no verdict, and the wait for the hub before its retry
//! (`docs/design/parks.md`, section 1).

use super::*;

/// What the harness says on a job that lost the hub mid-run or with its
/// `start` unanswered (`harness/src/fiber/hub.rs`).
const LOST_HUB_LINE: &str = "No answer before the connection was lost";
/// How long the retry of such a job waits for the hub to answer.
const HUB_WAIT: Duration = Duration::from_secs(120);
/// The pause between two asks.
const ASK_EVERY: Duration = Duration::from_secs(5);

/// Whether the job's final text or its harness's error output says it lost
/// the hub. The error output is read lossily: a stray invalid byte must not
/// hide the line.
pub(super) fn lost_hub(result: &JobResult) -> bool {
    [Some(&result.log), result.errors.as_ref()]
        .into_iter()
        .flatten()
        .filter_map(|path| std::fs::read(path).ok())
        .any(|bytes| String::from_utf8_lossy(&bytes).contains(LOST_HUB_LINE))
}

impl Conductor<'_> {
    /// Before the retry of a job that lost the hub: wait up to [`HUB_WAIT`]
    /// for the hub on its host to answer, keeping the claim. `false` when it
    /// never did. The job is not ended yet, so a pass that dies here decides
    /// it again.
    #[inline(never)]
    pub(super) fn wait_for_hub(
        &self,
        step: Step,
        spec: &JobSpec,
        job: JobId,
        handle: &JobHandle,
        key: &str,
    ) -> Result<bool, Halt> {
        let lease = self.settings().lease();
        let pause = ASK_EVERY.min(lease / 2).max(Duration::from_millis(1));
        let mut left = HUB_WAIT;
        loop {
            let answers = self.jobs.hub_answers(handle);
            if answers.map_err(|e| self.wait_failed(step, spec, job, key, e))? {
                return Ok(true);
            }
            if left.is_zero() {
                return Ok(false);
            }
            let now = pause.min(left);
            self.store.sleep(now);
            left -= now;
            if !self.store.renew_claim(spec.ticket, &self.holder, lease)? {
                Err(StoreError::ClaimLost {
                    ticket: spec.ticket,
                    holder: self.holder.clone(),
                })?;
            }
        }
    }
}
