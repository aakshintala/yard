use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};

use super::{JobHandle, JobKind, JobModel, JobOutput, JobResult, JobRunner, JobSpec, JobState};
use crate::ports::PortError;
use crate::types::Tier;

/// A job runner that runs nothing. Every job succeeds at once with empty
/// output (a review approves, a verify closes every finding) unless a test
/// scripted that kind's next job with [`FakeJobRunner::script`].
pub struct FakeJobRunner {
    scripted: RefCell<HashMap<JobKind, VecDeque<(JobState, JobOutput)>>>,
    jobs: RefCell<Vec<(JobSpec, JobState, JobOutput)>>,
    keys: RefCell<Vec<String>>,
    stopped: RefCell<Vec<String>>,
    fail_stop: std::cell::Cell<bool>,
    models: RefCell<HashMap<JobKind, JobModel>>,
}

impl FakeJobRunner {
    pub fn new() -> FakeJobRunner {
        FakeJobRunner {
            scripted: RefCell::new(HashMap::new()),
            jobs: RefCell::new(Vec::new()),
            keys: RefCell::new(Vec::new()),
            stopped: RefCell::new(Vec::new()),
            fail_stop: std::cell::Cell::new(false),
            models: RefCell::new(HashMap::new()),
        }
    }

    /// Say that jobs of `kind` run on `model` of `family` from now on.
    pub fn use_model(&self, kind: JobKind, model: &str, family: &str) {
        let model = JobModel {
            model: model.to_string(),
            family: family.to_string(),
        };
        self.models.borrow_mut().insert(kind, model);
    }

    /// Set how the next unscripted job of `kind` ends.
    pub fn script(&self, kind: JobKind, state: JobState, output: JobOutput) {
        self.scripted
            .borrow_mut()
            .entry(kind)
            .or_default()
            .push_back((state, output));
    }

    /// The spec of every job started so far, oldest first.
    pub fn started(&self) -> Vec<JobSpec> {
        self.jobs
            .borrow()
            .iter()
            .map(|(spec, _, _)| spec.clone())
            .collect()
    }

    /// The key of every job stopped so far, oldest first.
    pub fn stopped(&self) -> Vec<String> {
        self.stopped.borrow().clone()
    }

    /// Make the next `stop` fail, as a job that will not end would.
    pub fn fail_next_stop(&self) {
        self.fail_stop.set(true);
    }

    fn job(&self, handle: &JobHandle) -> Result<(JobState, JobOutput), PortError> {
        handle
            .0
            .strip_prefix("job-")
            .and_then(|number| number.parse::<usize>().ok())
            .and_then(|number| self.jobs.borrow().get(number.checked_sub(1)?).cloned())
            .map(|(_, state, output)| (state, output))
            .ok_or_else(|| PortError::Failed {
                port: "job_runner",
                message: format!("no job {}", handle.0),
            })
    }
}

impl Default for FakeJobRunner {
    fn default() -> FakeJobRunner {
        FakeJobRunner::new()
    }
}

fn default_output(kind: JobKind) -> JobOutput {
    match kind {
        JobKind::Review | JobKind::Behaviour => JobOutput::Review {
            findings: Vec::new(),
        },
        JobKind::Verify => JobOutput::Verify {
            open: Vec::new(),
            new: Vec::new(),
            surveyor: Vec::new(),
            preexisting: Vec::new(),
        },
        JobKind::Questions => JobOutput::Questions {
            questions: Vec::new(),
        },
        _ => JobOutput::None,
    }
}

impl JobRunner for FakeJobRunner {
    fn model(&self, kind: JobKind, _tier: Tier) -> Option<JobModel> {
        self.models.borrow().get(&kind).cloned()
    }

    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        self.keys.borrow_mut().push(key.to_string());
        let (state, output) = self
            .scripted
            .borrow_mut()
            .get_mut(&spec.kind)
            .and_then(VecDeque::pop_front)
            .unwrap_or_else(|| (JobState::Succeeded, default_output(spec.kind)));
        let mut jobs = self.jobs.borrow_mut();
        jobs.push((spec.clone(), state, output));
        Ok(JobHandle(format!("job-{}", jobs.len())))
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        let keys = self.keys.borrow();
        let index = keys.iter().position(|known| known == key);
        Ok(index.map(|index| JobHandle(format!("job-{}", index + 1))))
    }

    fn stop(&self, key: &str) -> Result<(), PortError> {
        if self.fail_stop.replace(false) {
            return Err(PortError::Failed {
                port: "job_runner",
                message: format!("job {key} still runs"),
            });
        }
        self.stopped.borrow_mut().push(key.to_string());
        Ok(())
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        Ok(self.job(job)?.0)
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        Ok(JobResult {
            log: format!("logs/{}.log", job.0),
            tokens: Some(100),
            output: self.job(job)?.1,
        })
    }
}
