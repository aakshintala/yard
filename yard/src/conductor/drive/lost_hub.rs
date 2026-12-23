//! A reviewer or verify job that lost Fiber's hub: how its ending is told
//! from another with no verdict, and the wait for the hub before its retry
//! (`docs/design/parks.md`, section 1).

use super::*;

/// What the harness says on a job that lost the hub mid-run or with its
/// `start` unanswered (`harness/src/fiber/hub.rs`).
const LOST_HUB_LINE: &str = "No answer before the connection was lost";
/// How long the retry of such a job waits for the hub to answer, the asks
/// themselves included.
const HUB_WAIT: Duration = Duration::from_secs(120);
/// The pause between two asks, and the most one ask gives the hub.
const ASK_EVERY: Duration = Duration::from_secs(5);
/// How long the stop of the session such a job left behind may take.
const STOP_WAIT: Duration = Duration::from_secs(30);

/// Whether the job's final text or its harness's error output says it lost
/// the hub. The error output is read lossily: a stray invalid byte must not
/// hide the line.
pub(super) fn lost_hub(result: &JobResult) -> bool {
    said(result).any(|text| text.contains(LOST_HUB_LINE))
}

/// The harness's error output and the job's final text, those it has.
fn said(result: &JobResult) -> impl Iterator<Item = String> {
    [result.errors.as_ref(), Some(&result.log)]
        .into_iter()
        .flatten()
        .filter_map(|path| std::fs::read(path).ok())
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// The id of the session a job that lost the hub left behind: the one it
/// recorded, else the one its line on the lost hub printed. `None` when it
/// has neither, as when `start` was never answered.
fn lost_session(result: &JobResult) -> Option<String> {
    let printed = || {
        said(result).find_map(|text| {
            let line = text.lines().find(|line| line.contains(LOST_HUB_LINE))?;
            let (_, after) = line.split_once("Session ")?;
            let id: String = after
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            (id.len() > 2 && id.starts_with("s_")).then_some(id)
        })
    };
    let recorded = result.usage.session_id.clone();
    recorded.filter(|id| !id.is_empty()).or_else(printed)
}

/// Count on `result` what `stop` read of the job's session. The session's
/// counts run over its whole life, the job's own among them, so each is the
/// larger of the two, never their sum.
fn count_session(result: &mut JobResult, stop: &SessionStop) {
    let usage = &mut result.usage;
    for (counted, read) in [
        (&mut usage.input_tokens, stop.input_tokens),
        (&mut usage.output_tokens, stop.output_tokens),
        (&mut usage.cache_read_tokens, stop.cache_read_tokens),
        (&mut usage.cache_write_tokens, stop.cache_write_tokens),
    ] {
        *counted = (*counted).max(read);
    }
    let read = stop.input_tokens.zip(stop.output_tokens);
    result.tokens = result.tokens.max(read.map(|(i, o)| i.saturating_add(o)));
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
        let began = self.store.monotonic();
        let left = || HUB_WAIT.saturating_sub(self.store.monotonic().saturating_sub(began));
        loop {
            let within = pause.min(left());
            if within.is_zero() {
                return Ok(false);
            }
            let answers = self
                .jobs
                .hub_answers(handle, within)
                .map_err(|e| self.wait_failed(step, spec, job, key, e))?;
            // An answer that came back past the deadline is too late: a
            // worker's reply can take longer than its ask of the hub.
            if answers && !left().is_zero() {
                return Ok(true);
            }
            self.store.sleep(pause.min(left()));
            if !self.store.renew_claim(spec.ticket, &self.holder, lease)? {
                Err(StoreError::ClaimLost {
                    ticket: spec.ticket,
                    holder: self.holder.clone(),
                })?;
            }
        }
    }

    /// Before the retry of a job that lost the hub, once the hub answers:
    /// stop the session the job left behind, on its host, and count that
    /// session's tokens on the job. Answers that session's id when it may
    /// still be running, which does not hold the retry back; a job with no
    /// id has nothing stopped.
    #[inline(never)]
    pub(super) fn stop_lost_session(
        &self,
        spec: &JobSpec,
        handle: &JobHandle,
        result: &mut JobResult,
    ) -> Result<Option<String>, Halt> {
        let Some(session) = lost_session(result) else {
            return Ok(None);
        };
        let lease = self.settings().lease();
        let renew = || match self.store.renew_claim(spec.ticket, &self.holder, lease)? {
            true => Ok(()),
            false => Err(StoreError::ClaimLost {
                ticket: spec.ticket,
                holder: self.holder.clone(),
            }),
        };
        renew()?;
        let within = STOP_WAIT.min(lease / 2);
        // A runner that cannot be asked stopped nothing.
        let stop = self
            .jobs
            .stop_session(handle, &session, within)
            .unwrap_or_default();
        renew()?;
        count_session(result, &stop);
        Ok((!stop.stopped).then_some(session))
    }

    /// End the job that lost the hub and park its ticket for a hub that
    /// stayed down, with no `job.retried`. Kept off `run_job`'s stack.
    #[inline(never)]
    pub(super) fn park_hub_down(
        &self,
        step: Step,
        spec: &JobSpec,
        job: JobId,
        state: JobState,
        result: JobResult,
    ) -> Halt {
        let spent = (result.tokens, result.usage);
        self.store
            .end_job_with_next_write(spec.ticket, job, state, &result.log, spent);
        Halt::Park(ParkReport {
            step,
            reason: ParkReason::Environment,
            seen: format!(
                "the hub on {} is down: the {} job (job {job}) lost it, and it did not \
                 answer within 2 minutes; the retry is not spent",
                self.host, spec.kind
            ),
            logs: vec![result.log],
        })
    }
}
