//! The job runner activations use, routing each `yard job run --slot`
//! helper to the host it was placed on (`docs/design/harness.md`,
//! section 1).
//!
//! Holds: [`PlacedRouter`], which sends every call about a placed helper's
//! key to that host's runner and every other call to the activations' own.
//!
//! Edit it for: where a placed job's calls go.

use std::time::Duration;

use super::{JobHandle, JobKind, JobResult, JobRunner, JobSpec, JobState, Pick, SessionStop};
use crate::ports::PortError;

/// The activations' runner, `home`, with the runners of the hosts helper
/// jobs were placed on, by key. Read once when it is made: a helper placed
/// later is reached through a router made later.
pub(crate) struct PlacedRouter {
    pub(crate) home: Box<dyn JobRunner>,
    pub(crate) placed: Vec<(String, Box<dyn JobRunner>)>,
}

impl PlacedRouter {
    fn by_key(&self, key: &str) -> &dyn JobRunner {
        self.placed
            .iter()
            .find(|(placed, _)| placed == key)
            .map_or(&*self.home, |(_, runner)| &**runner)
    }
}

impl JobRunner for PlacedRouter {
    fn await_stop(&self, ticket: crate::types::TicketId) {
        self.home.await_stop(ticket);
    }

    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        self.home.pick(spec)
    }

    fn ready(&self, key: &str) -> Result<(), PortError> {
        self.by_key(key).ready(key)
    }

    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        self.by_key(key).start(key, spec)
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.by_key(key).find(key)
    }

    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.by_key(key).stop(key)
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.by_key(&job.0).wait(job)
    }

    fn wait_for(&self, job: &JobHandle, timeout: Duration) -> Result<Option<JobState>, PortError> {
        self.by_key(&job.0).wait_for(job, timeout)
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        self.by_key(&job.0).result(job)
    }

    fn reported_tokens(&self, job: &JobHandle) -> Result<Option<u64>, PortError> {
        self.by_key(&job.0).reported_tokens(job)
    }

    fn hub_answers(&self, job: &JobHandle, within: Duration) -> Result<bool, PortError> {
        self.by_key(&job.0).hub_answers(job, within)
    }

    fn stop_session(
        &self,
        job: &JobHandle,
        session: &str,
        within: Duration,
    ) -> Result<SessionStop, PortError> {
        self.by_key(&job.0).stop_session(job, session, within)
    }

    fn compactions_confirmed(
        &self,
        job: &JobHandle,
        ended: bool,
    ) -> Result<Option<u32>, PortError> {
        self.by_key(&job.0).compactions_confirmed(job, ended)
    }

    fn send(&self, job: &JobHandle, text: &str) -> Result<harness::Sent, PortError> {
        self.by_key(&job.0).send(job, text)
    }

    fn tools(&self, job: &JobHandle) -> Option<crate::worker::protocol::JobTools> {
        self.by_key(&job.0).tools(job)
    }

    fn check_command(&self) -> Option<Vec<String>> {
        self.home.check_command()
    }

    fn slot(&self, key: &str) -> Option<u32> {
        self.by_key(key).slot(key)
    }

    fn splits_checks(&self) -> bool {
        self.home.splits_checks()
    }

    fn awaits_test(&self, job: &JobHandle) -> bool {
        self.by_key(&job.0).awaits_test(job)
    }

    fn test_slot_of(&self, job: &JobHandle) -> Option<u32> {
        self.by_key(&job.0).test_slot_of(job)
    }

    fn start_test(
        &self,
        job: &JobHandle,
        slot: u32,
        threads: Option<u32>,
    ) -> Result<(), PortError> {
        self.by_key(&job.0).start_test(job, slot, threads)
    }

    fn needs_token(&self, job: &JobHandle) -> bool {
        self.by_key(&job.0).needs_token(job)
    }

    fn give_token(&self, job: &JobHandle, token: super::LaneToken) -> Result<(), PortError> {
        self.by_key(&job.0).give_token(job, token)
    }

    fn ends_through_tool(&self, kind: JobKind) -> bool {
        self.home.ends_through_tool(kind)
    }

    fn reads_result(&self, kind: JobKind) -> bool {
        self.home.reads_result(kind)
    }

    fn can_resume(&self, job: &JobHandle) -> bool {
        self.by_key(&job.0).can_resume(job)
    }

    fn recorded_lost(&self, job: &JobHandle) -> bool {
        self.by_key(&job.0).recorded_lost(job)
    }

    fn supervisor_gone(&self, key: &str) -> bool {
        self.by_key(key).supervisor_gone(key)
    }

    fn same_harness(&self, job: &JobHandle, model: &str) -> bool {
        self.by_key(&job.0).same_harness(job, model)
    }

    fn finished_at(&self, job: &JobHandle) -> Option<crate::types::Timestamp> {
        self.by_key(&job.0).finished_at(job)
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
        self.by_key(key).resume(key, from, spec, prompt)
    }

    fn start_routed(
        &self,
        key: &str,
        spec: &JobSpec,
        review: Option<bool>,
    ) -> Result<JobHandle, PortError> {
        self.by_key(key).start_routed(key, spec, review)
    }

    fn resume_routed(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
        review: Option<bool>,
    ) -> Result<JobHandle, PortError> {
        self.by_key(key)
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
        };
        // Each runner knows only its own job: a call sent to the other
        // would find nothing.
        assert!(router.find("t-0-helper-1-2").unwrap().is_some());
        assert!(router.find("t-0-helper-1-1").unwrap().is_some());
        assert!(router.find("t-0-helper-1-3").unwrap().is_none());
    }
}
