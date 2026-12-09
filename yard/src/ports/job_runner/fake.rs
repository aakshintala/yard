use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};

use super::live;
use super::{
    JobHandle, JobKind, JobModel, JobOutput, JobResult, JobRunner, JobSpec, JobState, Pick, Usage,
};
use crate::ports::PortError;
use crate::types::Tier;

/// How a job ends, and its final text (or, once started, where it is) when
/// the test gave one.
type Scripted = (JobState, JobOutput, Option<String>);

/// What a test runs as a job starts, given the job's key: the job's own
/// `yard job end`, say.
type OnStart = Box<dyn FnOnce(&str) + Send>;

/// A job runner that runs nothing. Every job succeeds at once with empty
/// output (a review approves, a verify closes every finding) unless a test
/// scripted that kind's next job with [`FakeJobRunner::script`].
pub struct FakeJobRunner {
    scripted: RefCell<HashMap<JobKind, VecDeque<Scripted>>>,
    /// The next job of a kind's error output, as a test scripted it, and
    /// where each started job's is.
    errors: RefCell<HashMap<JobKind, VecDeque<(String, bool)>>>,
    error_files: RefCell<HashMap<String, String>>,
    jobs: RefCell<Vec<(JobSpec, Scripted)>>,
    keys: RefCell<Vec<String>>,
    stopped: RefCell<Vec<String>>,
    fail_stop: std::cell::Cell<bool>,
    fail_result: std::cell::Cell<bool>,
    /// Whether the next `start` fails, and whether its job launched first.
    fail_start: std::cell::Cell<Option<bool>>,
    models: RefCell<HashMap<JobKind, JobModel>>,
    lists: RefCell<HashMap<(JobKind, Tier), Vec<live::Model>>>,
    /// The harnesses this runner's host refuses, read off each list entry's
    /// own `harness`.
    refused: RefCell<Vec<String>>,
    resumable: std::cell::Cell<bool>,
    resumed: RefCell<Vec<(JobHandle, String)>>,
    usage: RefCell<Usage>,
    tokens: std::cell::Cell<Option<u64>>,
    held: std::cell::Cell<bool>,
    tools: RefCell<HashMap<String, crate::worker::protocol::JobTools>>,
    on_start: RefCell<HashMap<JobKind, VecDeque<OnStart>>>,
    check_command: RefCell<Option<Vec<String>>>,
    through_tool: std::cell::Cell<bool>,
    /// The kinds that end through the tool, when not every author's.
    tool_kinds: RefCell<Option<Vec<JobKind>>>,
    /// The files this runner wrote under the temp dir, removed when it drops.
    written: RefCell<Vec<std::path::PathBuf>>,
    /// `delegate` job records by tag, as `delegate list --tag` reads them.
    delegated: RefCell<Vec<FakeDelegated>>,
    /// `(activation tag, job id)` of each `delegate resume` an activation's
    /// shim saw: the job belongs to that activation, whatever its tag.
    shimmed: RefCell<Vec<(String, String)>>,
}

/// One `delegate` job record that carries a tag.
#[derive(Debug, Clone)]
struct FakeDelegated {
    id: String,
    tag: String,
    /// Input plus output tokens; `None` for a record with no usage.
    tokens: Option<u64>,
    running: bool,
    cancelled: bool,
}

impl FakeJobRunner {
    /// Say that this runner's jobs can run `yard job end`, as a live
    /// runner's do: a build must then record its result through it.
    pub fn through_tool(&self) {
        self.through_tool.set(true);
        *self.tool_kinds.borrow_mut() = None;
    }

    /// As [`FakeJobRunner::through_tool`], for jobs of `kinds` only: the
    /// others end as the runner reads them, as a test scripts.
    pub fn through_tool_for(&self, kinds: &[JobKind]) {
        self.through_tool.set(true);
        *self.tool_kinds.borrow_mut() = Some(kinds.to_vec());
    }

    pub fn new() -> FakeJobRunner {
        FakeJobRunner {
            through_tool: std::cell::Cell::new(false),
            tool_kinds: RefCell::new(None),
            written: RefCell::new(Vec::new()),
            scripted: RefCell::new(HashMap::new()),
            errors: RefCell::new(HashMap::new()),
            error_files: RefCell::new(HashMap::new()),
            jobs: RefCell::new(Vec::new()),
            keys: RefCell::new(Vec::new()),
            stopped: RefCell::new(Vec::new()),
            fail_stop: std::cell::Cell::new(false),
            fail_result: std::cell::Cell::new(false),
            fail_start: std::cell::Cell::new(None),
            models: RefCell::new(HashMap::new()),
            lists: RefCell::new(HashMap::new()),
            refused: RefCell::new(Vec::new()),
            resumable: std::cell::Cell::new(false),
            resumed: RefCell::new(Vec::new()),
            usage: RefCell::new(Usage::default()),
            tokens: std::cell::Cell::new(Some(100)),
            held: std::cell::Cell::new(false),
            tools: RefCell::new(HashMap::new()),
            on_start: RefCell::new(HashMap::new()),
            check_command: RefCell::new(None),
            delegated: RefCell::new(Vec::new()),
            shimmed: RefCell::new(Vec::new()),
        }
    }

    /// A `delegate` job an activation started with `DELEGATE_TAG=<tag>` in
    /// its environment, using `tokens` (`None`: its record gives no usage),
    /// still running or ended. Returns its id.
    pub fn delegate(&self, tag: &str, tokens: Option<u64>, running: bool) -> String {
        let mut delegated = self.delegated.borrow_mut();
        let id = format!("delegated-{}", delegated.len() + 1);
        delegated.push(FakeDelegated {
            id: id.clone(),
            tag: tag.to_string(),
            tokens,
            running,
            cancelled: false,
        });
        id
    }

    /// Activation `by` runs `delegate resume <id>` through its shim: the new
    /// job keeps the old record's tag whatever the resumer's environment,
    /// and the shim saves its id for `by`. It runs when `running`. Returns
    /// its id; `None` when there is no job `id`.
    pub fn resume_delegated(
        &self,
        by: i64,
        id: &str,
        tokens: Option<u64>,
        running: bool,
    ) -> Option<String> {
        let tag = self.delegated_tag(id)?;
        let new = self.delegate(&tag, tokens, running);
        self.shimmed
            .borrow_mut()
            .push((super::activation_tag(by), new.clone()));
        Some(new)
    }

    /// The tag on the `delegate` record `id`, when it has one.
    pub fn delegated_tag(&self, id: &str) -> Option<String> {
        let delegated = self.delegated.borrow();
        let job = delegated.iter().find(|job| job.id == id)?;
        Some(job.tag.clone())
    }

    /// The `delegate` jobs cancelled by [`JobRunner::end_delegated`], in order.
    pub fn cancelled_delegated(&self) -> Vec<String> {
        let delegated = self.delegated.borrow();
        let cancelled = delegated.iter().filter(|job| job.cancelled);
        cancelled.map(|job| job.id.clone()).collect()
    }

    /// Say what every job reports as its token total from now on; `None`
    /// for a job that reports no usage. 100 until set.
    pub fn use_tokens(&self, tokens: Option<u64>) {
        self.tokens.set(tokens);
    }

    /// Say what the job `handle` runs with, as its host would read it.
    pub fn set_tools(&self, handle: &str, tools: crate::worker::protocol::JobTools) {
        self.tools.borrow_mut().insert(handle.to_string(), tools);
    }

    /// Say what [`JobRunner::check_command`] gives from now on: `None`, the
    /// default, for no receipts.
    pub fn use_check_command(&self, command: Option<&[&str]>) {
        *self.check_command.borrow_mut() =
            command.map(|parts| parts.iter().map(|part| part.to_string()).collect());
    }

    /// Hold every job running: [`JobRunner::wait_for`] says it still runs
    /// until `hold(false)`.
    pub fn hold(&self, held: bool) {
        self.held.set(held);
    }

    /// Say what every job's record gives for its usage from now on.
    pub fn use_usage(&self, usage: Usage) {
        *self.usage.borrow_mut() = usage;
    }

    /// Say that jobs of `kind` run on `model` of `family` from now on.
    pub fn use_model(&self, kind: JobKind, model: &str, family: &str) {
        self.models
            .borrow_mut()
            .insert(kind, JobModel::of(model, family));
    }

    /// Say that jobs of `kind` at `tier` pick from `list` by the live
    /// runner's rules from now on.
    pub fn use_list(&self, kind: JobKind, tier: Tier, list: Vec<live::Model>) {
        self.lists.borrow_mut().insert((kind, tier), list);
    }

    /// Say that this runner's host refuses the harnesses `names` from now
    /// on: a list entry whose `harness` is one of them is passed over.
    pub fn refuse_harness(&self, names: &[&str]) {
        *self.refused.borrow_mut() = names.iter().map(ToString::to_string).collect();
    }

    /// Set how the next unscripted job of `kind` ends.
    pub fn script(&self, kind: JobKind, state: JobState, output: JobOutput) {
        self.scripted
            .borrow_mut()
            .entry(kind)
            .or_default()
            .push_back((state, output, None));
    }

    /// [`FakeJobRunner::script`] with the job's final text: its log is a file
    /// holding `text`, as the live runner's is.
    pub fn script_text(&self, kind: JobKind, state: JobState, output: JobOutput, text: &str) {
        self.scripted
            .borrow_mut()
            .entry(kind)
            .or_default()
            .push_back((state, output, Some(text.to_string())));
    }

    /// Give the next job of `kind` this error output, as a builtin harness
    /// writes its limit message to `stderr` and not to the job's text.
    pub fn script_errors(&self, kind: JobKind, errors: &str) {
        self.errors
            .borrow_mut()
            .entry(kind)
            .or_default()
            .push_back((errors.to_string(), false));
    }

    /// [`FakeJobRunner::script_errors`] with the error output at `path`,
    /// which a test may make one that cannot be read.
    pub fn script_errors_at(&self, kind: JobKind, path: &str) {
        self.errors
            .borrow_mut()
            .entry(kind)
            .or_default()
            .push_back((path.to_string(), true));
    }

    /// Run `hook` with the key of the next job of `kind` as it starts, before
    /// it ends: what the job itself does while it runs.
    pub fn on_start(&self, kind: JobKind, hook: impl FnOnce(&str) + Send + 'static) {
        self.on_start
            .borrow_mut()
            .entry(kind)
            .or_default()
            .push_back(Box::new(hook));
    }

    /// The spec of every job started so far, oldest first.
    pub fn started(&self) -> Vec<JobSpec> {
        self.jobs
            .borrow()
            .iter()
            .map(|(spec, _)| spec.clone())
            .collect()
    }

    /// The key of every job stopped so far, oldest first.
    pub fn stopped(&self) -> Vec<String> {
        self.stopped.borrow().clone()
    }

    /// Say that every ended job can be resumed from now on.
    pub fn resumable(&self) {
        self.resumable.set(true);
    }

    /// The job each resume went on from, and its prompt, oldest first.
    pub fn resumed(&self) -> Vec<(JobHandle, String)> {
        self.resumed.borrow().clone()
    }

    /// Make the next `stop` fail, as a job that will not end would.
    pub fn fail_next_stop(&self) {
        self.fail_stop.set(true);
    }

    /// Make the next `result` fail, as a worker that dropped would.
    pub fn fail_next_result(&self) {
        self.fail_result.set(true);
    }

    /// Make the next `start` fail. With `launched` the job runs anyway, as
    /// one does whose worker dropped before its reply came.
    pub fn fail_next_start(&self, launched: bool) {
        self.fail_start.set(Some(launched));
    }

    fn begin(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        self.keys.borrow_mut().push(key.to_string());
        let (state, output, text) = self
            .scripted
            .borrow_mut()
            .get_mut(&spec.kind)
            .and_then(VecDeque::pop_front)
            .unwrap_or_else(|| (JobState::Succeeded, default_output(spec.kind), None));
        // A build or fix job's report is read for the PR body, so it is a file, empty
        // unless scripted, as the live runner's always is.
        let text =
            text.or_else(|| matches!(spec.kind, JobKind::Build | JobKind::Fix).then(String::new));
        let log = match text {
            Some(text) => Some(self.write_text(&text)?),
            None => None,
        };
        let hook = self
            .on_start
            .borrow_mut()
            .get_mut(&spec.kind)
            .and_then(VecDeque::pop_front);
        if let Some(hook) = hook {
            hook(key);
        }
        let errors = self
            .errors
            .borrow_mut()
            .get_mut(&spec.kind)
            .and_then(VecDeque::pop_front);
        let errors = match errors {
            Some((path, true)) => Some(path),
            Some((text, false)) => Some(self.write_text(&text)?),
            None => None,
        };
        let mut jobs = self.jobs.borrow_mut();
        jobs.push((spec.clone(), (state, output, log)));
        let handle = format!("job-{}", jobs.len());
        // An activation runs through `delegate run` with its tag in the
        // environment, so its own record carries it, as the live one's does.
        if let Some(activation) = &spec.activation {
            let tag = super::activation_tag(activation.id);
            self.delegated.borrow_mut().push(FakeDelegated {
                id: handle.clone(),
                tag,
                tokens: self.tokens.get(),
                running: false,
                cancelled: false,
            });
        }
        if let Some(errors) = errors {
            self.error_files.borrow_mut().insert(handle.clone(), errors);
        }
        Ok(JobHandle(handle))
    }

    fn job(&self, handle: &JobHandle) -> Result<(JobState, JobOutput, Option<String>), PortError> {
        handle
            .0
            .strip_prefix("job-")
            .and_then(|number| number.parse::<usize>().ok())
            .and_then(|number| self.jobs.borrow().get(number.checked_sub(1)?).cloned())
            .map(|(_, scripted)| scripted)
            .ok_or_else(|| PortError::Failed {
                port: "job_runner",
                message: format!("no job {}", handle.0),
            })
    }
}

/// A test that ends, passing or panicking, leaves none of the runner's job
/// files behind.
impl Drop for FakeJobRunner {
    fn drop(&mut self) {
        for path in self.written.get_mut().drain(..) {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Default for FakeJobRunner {
    fn default() -> FakeJobRunner {
        FakeJobRunner::new()
    }
}

impl FakeJobRunner {
    /// Write a scripted job's text to a fresh file under the temp dir and
    /// return its path. The runner removes the file when it drops.
    fn write_text(&self, text: &str) -> Result<String, PortError> {
        self.write_with(|file| std::io::Write::write_all(file, text.as_bytes()))
    }

    /// [`FakeJobRunner::write_text`] with the write itself handed in, so a
    /// test can make it fail part way.
    fn write_with(
        &self,
        write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
    ) -> Result<String, PortError> {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("yard-fake-job-{}-{n}.txt", std::process::id()));
        // Owned before it is written: a process that exits as it writes
        // still leaves nothing.
        remove_at_exit(&path);
        self.written.borrow_mut().push(path.clone());
        write_or_remove(&path, write).map_err(|error| PortError::Failed {
            port: "job_runner",
            message: format!("{}: {error}", path.display()),
        })?;
        Ok(path.display().to_string())
    }
}

/// Create `path` and fill it with `write`. A write that fails, as on a full
/// disk, removes the partial file before the error goes back.
pub(crate) fn write_or_remove(
    path: &std::path::Path,
    write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let written = std::fs::File::create(path).and_then(|mut file| {
        write(&mut file)?;
        file.sync_all()
    });
    if written.is_err() {
        let _ = std::fs::remove_file(path);
    }
    written
}

/// Every job file a fake runner wrote in this process, removed again as the
/// process exits: a runner a test hands to a thread that never ends is never
/// dropped.
static WRITTEN: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());

fn remove_at_exit(path: &std::path::Path) {
    let mut written = WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
    if written.is_empty() {
        // SAFETY: `remove_written` is an `extern "C" fn()` that does not unwind.
        unsafe { libc::atexit(remove_written) };
    }
    written.push(path.to_path_buf());
}

extern "C" fn remove_written() {
    // Wait for the list rather than skip it: a holder only pushes one path,
    // and other threads still run while the process exits, so it lets go.
    let written = WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
    for path in written.iter() {
        let _ = std::fs::remove_file(path);
    }
}

fn default_output(kind: JobKind) -> JobOutput {
    match kind {
        JobKind::Review | JobKind::Behaviour => JobOutput::Review {
            findings: Vec::new(),
        },
        JobKind::Verify => JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open: Vec::new(),
            new: Vec::new(),
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
        },
        JobKind::Questions => JobOutput::Questions {
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
        },
        JobKind::Diagnose => JobOutput::Diagnosis(super::Diagnosis::Confirmed {
            file: "src/lib.rs".to_string(),
            line: 1,
            test: Some("lib::reproduces".to_string()),
            command: None,
            local: true,
            ci_job: None,
        }),
        _ => JobOutput::None,
    }
}

impl JobRunner for FakeJobRunner {
    fn ends_through_tool(&self, kind: JobKind) -> bool {
        self.through_tool.get()
            && self
                .tool_kinds
                .borrow()
                .as_ref()
                .is_none_or(|kinds| kinds.contains(&kind))
    }

    fn check_command(&self) -> Option<Vec<String>> {
        self.check_command.borrow().clone()
    }

    fn pick(&self, spec: &JobSpec) -> Option<Pick> {
        if let Some(list) = self.lists.borrow().get(&(spec.kind, spec.tier)) {
            let refused = self.refused.borrow();
            return Some(live::pick_refused(list, spec, |entry| {
                entry.harness.clone().filter(|name| refused.contains(name))
            }));
        }
        let chosen = self.models.borrow().get(&spec.kind).cloned()?;
        Some(Pick {
            chosen: Some(chosen),
            skipped: Vec::new(),
            list: Vec::new(),
            marked: Vec::new(),
            harness_gap: false,
        })
    }

    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        match self.fail_start.take() {
            None => self.begin(key, spec),
            Some(launched) => {
                if launched {
                    self.begin(key, spec)?;
                }
                Err(PortError::Failed {
                    port: "job_runner",
                    message: "the worker dropped".to_string(),
                })
            }
        }
    }

    fn tools(&self, job: &JobHandle) -> Option<crate::worker::protocol::JobTools> {
        self.tools.borrow().get(&job.0).cloned()
    }

    fn can_resume(&self, job: &JobHandle) -> bool {
        self.resumable.get() && self.job(job).is_ok()
    }

    /// A resume ends as a started job does: as the kind's next scripted job.
    fn resume(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        if !self.can_resume(from) {
            return Err(PortError::Failed {
                port: "job_runner",
                message: format!("job {} cannot be resumed", from.0),
            });
        }
        self.resumed
            .borrow_mut()
            .push((from.clone(), prompt.to_string()));
        let handle = self.begin(key, spec)?;
        // `delegate resume` keeps the old record's tag.
        if let Some(tag) = self.delegated_tag(&from.0) {
            let mut delegated = self.delegated.borrow_mut();
            if let Some(job) = delegated.iter_mut().find(|job| job.id == handle.0) {
                job.tag = tag;
            }
        }
        Ok(handle)
    }

    /// Cancels the running jobs carrying `tag` or resumed by the activation
    /// of that tag, then sums them all, `own` left out: a job another
    /// activation resumed is not counted by this one. Without `stop` nothing
    /// is cancelled, and the jobs still running are left out.
    fn end_delegated(
        &self,
        tag: &str,
        own: &[JobHandle],
        stop: bool,
    ) -> Result<Option<crate::store::Delegated>, PortError> {
        let mut ended = crate::store::Delegated::default();
        let mut delegated = self.delegated.borrow_mut();
        let shimmed = self.shimmed.borrow();
        let ours = |job: &FakeDelegated| {
            let by = shimmed.iter().find(|(_, id)| *id == job.id);
            match by {
                Some((by, _)) => by == tag,
                None => job.tag == tag,
            }
        };
        for job in delegated
            .iter_mut()
            .filter(|job| ours(job) && !own.iter().any(|own| own.0 == job.id))
        {
            if job.running {
                if !stop {
                    continue;
                }
                job.running = false;
                job.cancelled = true;
            }
            ended.jobs += 1;
            match job.tokens {
                Some(tokens) => ended.tokens += tokens,
                None => ended.unknown += 1,
            }
        }
        Ok(Some(ended))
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

    fn wait_for(
        &self,
        job: &JobHandle,
        _: std::time::Duration,
    ) -> Result<Option<JobState>, PortError> {
        match self.held.get() {
            true => Ok(None),
            false => self.wait(job).map(Some),
        }
    }

    /// What every job is told to report ([`FakeJobRunner::use_tokens`]),
    /// while it runs as well as when it ended.
    fn reported_tokens(&self, job: &JobHandle) -> Result<Option<u64>, PortError> {
        let _ = job;
        Ok(self.tokens.get())
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        if self.fail_result.replace(false) {
            return Err(PortError::Failed {
                port: "job_runner",
                message: "the worker dropped".to_string(),
            });
        }
        let (_, output, log) = self.job(job)?;
        Ok(JobResult {
            log: log.unwrap_or_else(|| format!("logs/{}.log", job.0)),
            tokens: self.tokens.get(),
            usage: self.usage.borrow().clone(),
            output,
            errors: self.error_files.borrow().get(&job.0).cloned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A write that fails part way, as on a full disk, leaves no partial file.
    #[test]
    fn a_failed_write_leaves_no_partial_file() {
        let runner = FakeJobRunner::new();
        let mut began = false;
        let error = runner
            .write_with(|file| {
                std::io::Write::write_all(file, b"half a job")?;
                began = file.metadata()?.len() > 0;
                Err(std::io::Error::from_raw_os_error(libc::ENOSPC))
            })
            .unwrap_err();
        assert!(began, "the write began");
        let PortError::Failed { message, .. } = error else {
            panic!("{error:?}");
        };
        let file = message.split(": ").next().unwrap();
        assert!(file.contains("yard-fake-job-"), "{message}");
        assert!(!std::path::Path::new(file).exists(), "{file} was left");
        // The runner still owns the path, as it did before the write.
        assert_eq!(runner.written.borrow().len(), 1);
    }

    /// A write that succeeds keeps its file until the runner drops.
    #[test]
    fn a_written_file_goes_when_the_runner_drops() {
        let runner = FakeJobRunner::new();
        let path = runner.write_text("a job").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "a job");
        drop(runner);
        assert!(!std::path::Path::new(&path).exists());
    }
}
