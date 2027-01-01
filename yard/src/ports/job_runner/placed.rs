//! The job runner activations use, routing each `yard job run --slot`
//! helper to the host it was placed on, and each edit job to the service
//! host's worker (`docs/design/harness.md`, section 1 and Edit mode).
//!
//! Holds: [`PlacedRouter`], which sends every call about a placed helper's
//! or an edit job's key to that host's runner and every other call to the
//! activations' own.
//!
//! Edit it for: where a placed job's calls go.

use std::time::Duration;

use super::{
    JobHandle, JobKind, JobResult, JobRunner, JobSpec, JobState, Pick, SessionStop, TargetTool,
};
use crate::ports::PortError;
use crate::worker::protocol::TargetCheck;

/// The activations' runner, `home`, with the runners of the hosts helper
/// jobs were placed on, by key. Read once when it is made: a helper placed
/// later is reached through a router made later.
pub(crate) struct PlacedRouter {
    pub(crate) home: Box<dyn JobRunner>,
    pub(crate) placed: Vec<(String, Box<dyn JobRunner>)>,
    /// Where edit jobs run, when not at home. Asked at each call, so it
    /// reaches the start of a job recorded after the router was made.
    pub(crate) edits: Option<EditRoute>,
}

/// Whether a job key is an edit job's.
pub(crate) type IsEdit = Box<dyn Fn(&str) -> Result<bool, PortError>>;

/// The runner of edit jobs, and whether a key is an edit job's.
pub(crate) struct EditRoute {
    pub(crate) is_edit: IsEdit,
    pub(crate) runner: Box<dyn JobRunner>,
}

impl PlacedRouter {
    /// An error when the store cannot say whether `key` is an edit job's:
    /// guessing would call the wrong account's runner.
    fn by_key(&self, key: &str) -> Result<&dyn JobRunner, PortError> {
        if let Some((_, runner)) = self.placed.iter().find(|(placed, _)| placed == key) {
            return Ok(&**runner);
        }
        match &self.edits {
            Some(edits) if (edits.is_edit)(key)? => Ok(&*edits.runner),
            _ => Ok(&*self.home),
        }
    }
}

impl JobRunner for PlacedRouter {
    fn scrub_handoff(&self, key: &str, form: &str) -> Result<String, PortError> {
        self.by_key(key)?.scrub_handoff(key, form)
    }
    fn ended_session_events(
        &self,
        key: &str,
        from: u64,
    ) -> Result<Option<(Vec<serde_json::Value>, bool)>, PortError> {
        self.by_key(key)?.ended_session_events(key, from)
    }
    fn await_stop(&self, ticket: crate::types::TicketId) {
        self.home.await_stop(ticket);
    }

    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        self.home.pick(spec)
    }

    fn ready(&self, key: &str) -> Result<(), PortError> {
        self.by_key(key)?.ready(key)
    }

    fn open_relay(&self, key: &str) -> Result<(), PortError> {
        self.by_key(key)?.open_relay(key)
    }

    fn target_tool(
        &self,
        key: &str,
        harness: &str,
        program: &str,
    ) -> Result<Option<TargetTool>, PortError> {
        self.by_key(key)?.target_tool(key, harness, program)
    }

    fn target_check(
        &self,
        key: &str,
        harness: &str,
        program: &str,
        version: &str,
        run: &str,
    ) -> Result<TargetCheck, PortError> {
        self.by_key(key)?
            .target_check(key, harness, program, version, run)
    }

    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        self.by_key(key)?.start(key, spec)
    }

    fn rerun_check(
        &self,
        key: &str,
        spec: &JobSpec,
        first: &super::CheckRerun,
    ) -> Result<JobHandle, PortError> {
        self.by_key(key)?.rerun_check(key, spec, first)
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.by_key(key)?.find(key)
    }

    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.by_key(key)?.stop(key)
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.by_key(&job.0)?.wait(job)
    }

    fn wait_for(&self, job: &JobHandle, timeout: Duration) -> Result<Option<JobState>, PortError> {
        self.by_key(&job.0)?.wait_for(job, timeout)
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.by_key(&job.0)?.result(job)
    }

    fn reported_tokens(&self, job: &JobHandle) -> Result<Option<u64>, PortError> {
        self.by_key(&job.0)?.reported_tokens(job)
    }

    fn hub_answers(&self, job: &JobHandle, within: Duration) -> Result<bool, PortError> {
        self.by_key(&job.0)?.hub_answers(job, within)
    }

    fn stop_session(
        &self,
        job: &JobHandle,
        session: &str,
        within: Duration,
    ) -> Result<SessionStop, PortError> {
        self.by_key(&job.0)?.stop_session(job, session, within)
    }

    fn compactions_confirmed(
        &self,
        job: &JobHandle,
        ended: bool,
    ) -> Result<Option<u32>, PortError> {
        self.by_key(&job.0)?.compactions_confirmed(job, ended)
    }

    fn send_durable(
        &self,
        job: &JobHandle,
        delivery: i64,
        text: &str,
    ) -> Result<harness::Sent, PortError> {
        self.by_key(&job.0)?.send_durable(job, delivery, text)
    }

    fn send(&self, job: &JobHandle, text: &str) -> Result<harness::Sent, PortError> {
        self.by_key(&job.0)?.send(job, text)
    }

    fn tools(&self, job: &JobHandle) -> Option<crate::worker::protocol::JobTools> {
        self.by_key(&job.0).ok()?.tools(job)
    }

    fn check_command(&self) -> Option<Vec<String>> {
        self.home.check_command()
    }

    fn slot(&self, key: &str) -> Option<u32> {
        self.by_key(key).ok()?.slot(key)
    }

    fn splits_checks(&self) -> bool {
        self.home.splits_checks()
    }

    fn awaits_test(&self, job: &JobHandle) -> bool {
        self.by_key(&job.0)
            .is_ok_and(|runner| runner.awaits_test(job))
    }

    fn test_slot_of(&self, job: &JobHandle) -> Option<u32> {
        self.by_key(&job.0).ok()?.test_slot_of(job)
    }

    fn start_test(
        &self,
        job: &JobHandle,
        slot: u32,
        threads: Option<u32>,
    ) -> Result<(), PortError> {
        self.by_key(&job.0)?.start_test(job, slot, threads)
    }

    fn needs_token(&self, job: &JobHandle) -> bool {
        self.by_key(&job.0)
            .is_ok_and(|runner| runner.needs_token(job))
    }

    fn give_token(&self, job: &JobHandle, token: super::LaneToken) -> Result<(), PortError> {
        self.by_key(&job.0)?.give_token(job, token)
    }

    fn ends_through_tool(&self, kind: JobKind) -> bool {
        self.home.ends_through_tool(kind)
    }

    fn reads_result(&self, kind: JobKind) -> bool {
        self.home.reads_result(kind)
    }

    fn can_resume(&self, job: &JobHandle) -> bool {
        self.by_key(&job.0)
            .is_ok_and(|runner| runner.can_resume(job))
    }

    fn recorded_lost(&self, job: &JobHandle) -> bool {
        self.by_key(&job.0)
            .is_ok_and(|runner| runner.recorded_lost(job))
    }

    fn supervisor_gone(&self, key: &str) -> bool {
        self.by_key(key)
            .is_ok_and(|runner| runner.supervisor_gone(key))
    }

    fn same_harness(&self, job: &JobHandle, model: &str) -> bool {
        self.by_key(&job.0)
            .is_ok_and(|runner| runner.same_harness(job, model))
    }

    fn finished_at(&self, job: &JobHandle) -> Option<crate::types::Timestamp> {
        self.by_key(&job.0).ok()?.finished_at(job)
    }

    fn recorded_by(&self, kind: JobKind) -> Option<String> {
        self.home.recorded_by(kind)
    }

    fn resume(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        self.by_key(key)?.resume(key, from, spec, prompt)
    }

    fn start_routed(
        &self,
        key: &str,
        spec: &JobSpec,
        review: Option<bool>,
    ) -> Result<JobHandle, PortError> {
        self.by_key(key)?.start_routed(key, spec, review)
    }

    fn resume_routed(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
        review: Option<bool>,
    ) -> Result<JobHandle, PortError> {
        self.by_key(key)?
            .resume_routed(key, from, spec, prompt, review)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::job_runner::fake::FakeJobRunner;

    #[test]
    fn a_placed_key_goes_to_its_host_and_every_other_key_home() {
        let home = FakeJobRunner::new();
        let placed = FakeJobRunner::new();
        home.know("t-0-helper-1-1");
        placed.know("t-0-helper-1-2");
        let router = PlacedRouter {
            home: Box::new(home),
            placed: vec![("t-0-helper-1-2".to_string(), Box::new(placed))],
            edits: None,
        };
        // Each runner knows only its own job: a call sent to the other
        // would find nothing.
        assert!(router.find("t-0-helper-1-2").unwrap().is_some());
        assert!(router.find("t-0-helper-1-1").unwrap().is_some());
        assert!(router.find("t-0-helper-1-3").unwrap().is_none());
    }
}
