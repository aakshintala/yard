use super::{JobHandle, JobResult, JobRunner, JobSpec, JobState};
use crate::ports::PortError;

/// The real job runner. Not written yet: every call says so.
pub struct LiveJobRunner;

fn not_implemented<T>(operation: &'static str) -> Result<T, PortError> {
    Err(PortError::NotImplemented {
        port: "job_runner",
        operation,
    })
}

impl JobRunner for LiveJobRunner {
    fn start(&self, _key: &str, _spec: &JobSpec) -> Result<JobHandle, PortError> {
        not_implemented("start")
    }

    fn find(&self, _key: &str) -> Result<Option<JobHandle>, PortError> {
        not_implemented("find")
    }

    fn wait(&self, _job: &JobHandle) -> Result<JobState, PortError> {
        not_implemented("wait")
    }

    fn result(&self, _job: &JobHandle) -> Result<JobResult, PortError> {
        not_implemented("result")
    }
}
