//! The fake job runner: jobs that end as a test scripts them, with the specs
//! they were started with kept for the test to read.
//!
//! Edit it for: A change to the `JobRunner` port, in the same PR as `mod.rs`, or
//! a new ending a test needs to stage.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use super::live;
use super::{
    JobHandle, JobKind, JobModel, JobOutput, JobResult, JobRunner, JobSpec, JobState, Pick,
    SessionStop, TargetTool, Usage,
};
use crate::ports::PortError;
use crate::types::Tier;
use crate::worker::protocol::TargetCheck;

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
    /// The split checks, by handle, whose tests run in a test slot, and
    /// those whose build passed and waits for one.
    test_halves: RefCell<HashMap<String, u32>>,
    awaiting_tests: RefCell<std::collections::HashSet<String>>,
    scripted: RefCell<HashMap<JobKind, VecDeque<Scripted>>>,
    session_scripts: RefCell<HashMap<JobKind, VecDeque<Vec<serde_json::Value>>>>,
    session_events: RefCell<HashMap<String, Vec<serde_json::Value>>>,
    /// The next job of a kind's error output, as a test scripted it, and
    /// where each started job's is.
    errors: RefCell<HashMap<JobKind, VecDeque<(String, bool)>>>,
    error_files: RefCell<HashMap<String, String>>,
    /// Whether each scripted job of a kind is cut short, in step with
    /// `scripted`, and the handles of the jobs that were.
    cuts: RefCell<HashMap<JobKind, VecDeque<bool>>>,
    cut: RefCell<std::collections::HashSet<String>>,
    /// Kinds whose scripted cut jobs the runner records `lost`, and the jobs.
    lost_kinds: RefCell<std::collections::HashSet<JobKind>>,
    lost_cuts: RefCell<std::collections::HashSet<String>>,
    /// An error the next `result` fails with, losing its job.
    lose_result: RefCell<Option<String>>,
    jobs: RefCell<Vec<(JobSpec, Scripted)>>,
    keys: RefCell<Vec<String>>,
    stopped: RefCell<Vec<String>>,
    fail_stop: std::cell::Cell<bool>,
    /// The session id of every `stop_session`, oldest first, and what each
    /// answers when set.
    session_stops: RefCell<Vec<String>>,
    session_stop: RefCell<Option<SessionStop>>,
    fail_result: std::cell::Cell<bool>,
    /// What `keep_slot` answers.
    keep_slot: std::cell::Cell<Option<bool>>,
    /// What runs, once, when the next `wait_for` fails: a host that lost the
    /// job answers the wait with an error, after yardd has ended the job.
    fail_wait: RefCell<Option<Box<dyn FnOnce() + Send>>>,
    /// Run at each `stop`, before it answers.
    on_stop: RefCell<Option<Box<dyn Fn() + Send>>>,
    on_resume: RefCell<Option<Box<dyn Fn() + Send>>>,
    /// The error the next `wait_for` fails with, as a host whose job dir or
    /// `exit` is gone answers, and the handles of the jobs so lost: `find`
    /// no longer finds them.
    lose_wait: RefCell<Option<String>>,
    lost: RefCell<std::collections::HashSet<String>>,
    /// Whether the next `start` fails, and whether its job launched first.
    fail_start: std::cell::Cell<Option<bool>>,
    /// Whether its host cannot be reached for a new job.
    unreachable: std::cell::Cell<bool>,
    /// What its runner on another machine says of a tool.
    target: RefCell<Option<TargetTool>>,
    /// Why that runner cannot be asked, when it cannot.
    /// The end of the keys that fail, `""` for every key, and why.
    unaskable: RefCell<Option<(String, String)>>,
    /// What that runner says of a tool's check, and each attempt asked for:
    /// the tool, the version and the attempt's name.
    target_check: RefCell<Option<Result<TargetCheck, String>>>,
    target_checks: RefCell<Vec<(String, String, String)>>,
    /// How many more waits answer before one finds the host gone.
    host_drop: std::cell::Cell<Option<u32>>,
    models: RefCell<HashMap<JobKind, JobModel>>,
    lists: RefCell<HashMap<(JobKind, Tier), Vec<live::Model>>>,
    /// The harnesses this runner's host refuses, read off each list entry's
    /// own `harness`.
    refused: RefCell<Vec<String>>,
    /// The `models` override each pick was asked with, in order.
    pick_models: RefCell<Vec<(JobKind, Option<JobKind>)>>,
    resumable: std::cell::Cell<bool>,
    /// A cut job's session cannot be resumed: its harness left no session
    /// file behind.
    cuts_unresumable: std::cell::Cell<bool>,
    /// A resume the runner refuses at once although the job could be resumed.
    resume_refused: std::cell::Cell<bool>,
    /// The harness that serves a model is not the one the ended job ran in.
    harness_changed: std::cell::Cell<bool>,
    /// When the harness last ran each ended job, by handle, as a test says.
    finished: RefCell<HashMap<String, crate::types::Timestamp>>,
    resumed: RefCell<Vec<(JobHandle, String)>>,
    /// The harness session each started job ran in, by handle: a new one
    /// for a start, its `from`'s for a resume. Reported as the job's
    /// `session_id` once [`FakeJobRunner::resumable`] is set.
    sessions: RefCell<HashMap<String, String>>,
    /// The spec each resume was given, oldest first.
    resumed_specs: RefCell<Vec<JobSpec>>,
    usage: RefCell<Usage>,
    tokens: std::cell::Cell<Option<u64>>,
    confirmed: std::cell::Cell<Option<u32>>,
    /// How many more asks of the hub say it does not answer.
    hub_down: std::cell::Cell<u32>,
    /// How long each ask of the hub gave it to answer, in order.
    hub_bounds: RefCell<Vec<Duration>>,
    /// What each ask of the hub takes, and the clock it passes on.
    hub_ask_takes: RefCell<Option<(std::sync::Arc<dyn crate::ports::clock::Clock>, Duration)>>,
    pending: std::cell::Cell<u32>,
    held: std::cell::Cell<bool>,
    /// The jobs held whatever `held` says, by handle.
    held_jobs: RefCell<std::collections::HashSet<String>>,
    /// Holds each job to its spec's own limit by this clock, once set.
    limits: RefCell<Option<std::sync::Arc<dyn crate::ports::clock::Clock>>>,
    /// When each job started while `limits` was set, by handle.
    began: RefCell<HashMap<String, crate::types::Timestamp>>,
    /// How many more waits give "not finished" before the job's end shows.
    slow_waits: std::cell::Cell<u32>,
    tools: RefCell<HashMap<String, crate::worker::protocol::JobTools>>,
    on_start: RefCell<HashMap<JobKind, VecDeque<OnStart>>>,
    check_command: RefCell<Option<Vec<String>>>,
    through_tool: std::cell::Cell<bool>,
    /// The kinds that end through the tool, when not every author's.
    tool_kinds: RefCell<Option<Vec<JobKind>>>,
    /// The kinds whose result this runner cannot give, as a `--direct`
    /// run's live runner cannot.
    unread: RefCell<Vec<JobKind>>,
    /// The files this runner wrote under the temp dir, removed when it drops.
    written: RefCell<Vec<std::path::PathBuf>>,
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

    /// Say that this runner cannot give the result of jobs of `kinds`, as
    /// a `--direct` run's runner cannot for a review, verify or diagnose.
    pub fn unread(&self, kinds: &[JobKind]) {
        *self.unread.borrow_mut() = kinds.to_vec();
    }

    /// Say that the check under `handle` is in its test half, in test slot
    /// `slot`, as one found running after a restart.
    #[cfg(test)]
    pub(crate) fn test_half(&self, handle: &str, slot: u32) {
        self.test_halves
            .borrow_mut()
            .insert(handle.to_string(), slot);
    }

    /// Say that the check under `handle` built alone and waits for tests.
    #[cfg(test)]
    pub(crate) fn awaits_tests(&self, handle: &str) {
        self.awaiting_tests.borrow_mut().insert(handle.to_string());
    }

    pub fn new() -> FakeJobRunner {
        FakeJobRunner {
            test_halves: RefCell::new(HashMap::new()),
            keep_slot: std::cell::Cell::new(None),
            awaiting_tests: RefCell::new(std::collections::HashSet::new()),
            limits: RefCell::new(None),
            began: RefCell::new(HashMap::new()),
            through_tool: std::cell::Cell::new(false),
            tool_kinds: RefCell::new(None),
            unread: RefCell::new(Vec::new()),
            written: RefCell::new(Vec::new()),
            scripted: RefCell::new(HashMap::new()),
            session_scripts: RefCell::new(HashMap::new()),
            session_events: RefCell::new(HashMap::new()),
            errors: RefCell::new(HashMap::new()),
            error_files: RefCell::new(HashMap::new()),
            cuts: RefCell::new(HashMap::new()),
            cut: RefCell::new(std::collections::HashSet::new()),
            lost_kinds: RefCell::new(std::collections::HashSet::new()),
            lost_cuts: RefCell::new(std::collections::HashSet::new()),
            lose_result: RefCell::new(None),
            jobs: RefCell::new(Vec::new()),
            keys: RefCell::new(Vec::new()),
            stopped: RefCell::new(Vec::new()),
            session_stops: RefCell::default(),
            session_stop: RefCell::default(),
            fail_stop: std::cell::Cell::new(false),
            fail_result: std::cell::Cell::new(false),
            fail_wait: RefCell::new(None),
            on_stop: RefCell::new(None),
            on_resume: RefCell::new(None),
            lose_wait: RefCell::new(None),
            lost: RefCell::new(std::collections::HashSet::new()),
            fail_start: std::cell::Cell::new(None),
            unreachable: std::cell::Cell::new(false),
            target: RefCell::default(),
            unaskable: RefCell::default(),
            target_check: RefCell::default(),
            target_checks: RefCell::default(),
            host_drop: std::cell::Cell::new(None),
            models: RefCell::new(HashMap::new()),
            lists: RefCell::new(HashMap::new()),
            refused: RefCell::new(Vec::new()),
            pick_models: RefCell::new(Vec::new()),
            resumable: std::cell::Cell::new(false),
            cuts_unresumable: std::cell::Cell::new(false),
            resume_refused: std::cell::Cell::new(false),
            harness_changed: std::cell::Cell::new(false),
            finished: RefCell::new(HashMap::new()),
            resumed: RefCell::new(Vec::new()),
            sessions: RefCell::new(HashMap::new()),
            resumed_specs: RefCell::new(Vec::new()),
            usage: RefCell::new(Usage::default()),
            tokens: std::cell::Cell::new(Some(100)),
            confirmed: std::cell::Cell::new(None),
            hub_down: std::cell::Cell::new(0),
            hub_bounds: RefCell::default(),
            hub_ask_takes: RefCell::default(),
            pending: std::cell::Cell::new(0),
            held: std::cell::Cell::new(false),
            held_jobs: RefCell::default(),
            slow_waits: std::cell::Cell::new(0),
            tools: RefCell::new(HashMap::new()),
            on_start: RefCell::new(HashMap::new()),
            check_command: RefCell::new(None),
        }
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
    /// Make the next `waits` calls of `wait_for` give `None`, as a job whose
    /// supervisor runs and has written no `exit` does; `find` still gives it.
    pub fn slow_waits(&self, waits: u32) {
        self.slow_waits.set(waits);
    }

    #[cfg(test)]
    pub(crate) fn hold(&self, held: bool) {
        self.held.set(held);
    }

    /// Hold the job `handle` running, or let it end, apart from the others.
    #[cfg(test)]
    pub(crate) fn hold_job(&self, handle: &str, held: bool) {
        let mut jobs = self.held_jobs.borrow_mut();
        match held {
            true => jobs.insert(handle.to_string()),
            false => jobs.remove(handle),
        };
    }

    /// Hold each job started from now on to the `timeout_ms` of its spec by
    /// `clock`, as the live supervisor does: one held past it has failed.
    #[cfg(test)]
    pub(crate) fn hold_to_limits(&self, clock: std::sync::Arc<dyn crate::ports::clock::Clock>) {
        *self.limits.borrow_mut() = Some(clock);
    }

    /// Whether the job `handle` is past its limit; it is then failed, with
    /// a text that says so.
    fn past_limit(&self, handle: &str) -> Result<bool, PortError> {
        let (Some(clock), Some(began)) = (
            self.limits.borrow().clone(),
            self.began.borrow().get(handle).copied(),
        ) else {
            return Ok(false);
        };
        let ran = clock.now().0 - began.0;
        let Some(index) = handle
            .strip_prefix("job-")
            .and_then(|number| number.parse::<usize>().ok()?.checked_sub(1))
        else {
            return Ok(false);
        };
        let limit = self.jobs.borrow()[index]
            .0
            .activation
            .as_ref()
            .map(|job| job.timeout_ms);
        let Some(limit) = limit.filter(|limit| ran >= *limit as i64) else {
            return Ok(false);
        };
        let text = self.write_text(&format!("ran past its timeout of {} s", limit / 1000))?;
        self.jobs.borrow_mut()[index].1 = (JobState::Failed, JobOutput::None, Some(text));
        Ok(true)
    }

    /// Say how many compactions every job's transcript shows a later turn
    /// after, running or ended, from now on; `None`, the default, for a
    /// runner that cannot tell.
    #[cfg(test)]
    pub(crate) fn use_compactions_confirmed(&self, count: Option<u32>) {
        self.confirmed.set(count);
    }

    /// Say how many compactions every job's transcript shows that no turn
    /// followed: counted once the job has ended, not while it runs.
    #[cfg(test)]
    pub(crate) fn use_compactions_pending(&self, count: u32) {
        self.pending.set(count);
    }

    /// Say the hub does not answer the next `asks` times it is asked;
    /// `u32::MAX` for one that stays down. It answers by default.
    pub fn use_hub_down(&self, asks: u32) {
        self.hub_down.set(asks);
    }

    /// Let each ask of the hub take `takes` on `clock`, whatever bound it is
    /// given, as a worker slow to reply does. An ask takes no time by default.
    pub fn use_hub_ask_takes(
        &self,
        clock: std::sync::Arc<dyn crate::ports::clock::Clock>,
        takes: Duration,
    ) {
        *self.hub_ask_takes.borrow_mut() = Some((clock, takes));
    }

    /// How long each ask of the hub gave it to answer, in order.
    pub fn hub_bounds(&self) -> Vec<Duration> {
        self.hub_bounds.borrow().clone()
    }

    /// How many times the hub was asked whether it answers.
    pub fn hub_asked(&self) -> usize {
        self.hub_bounds.borrow().len()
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
    /// The `models` override each pick was asked with, by job kind.
    pub fn pick_models(&self) -> Vec<(JobKind, Option<JobKind>)> {
        self.pick_models.borrow().clone()
    }

    pub fn refuse_harness(&self, names: &[&str]) {
        *self.refused.borrow_mut() = names.iter().map(ToString::to_string).collect();
    }

    /// Supply the redacted session events for the next job of this kind.
    pub fn script_session_events(&self, kind: JobKind, events: Vec<serde_json::Value>) {
        self.session_scripts
            .borrow_mut()
            .entry(kind)
            .or_default()
            .push_back(events);
    }

    /// Set how the next unscripted job of `kind` ends.
    pub fn script(&self, kind: JobKind, state: JobState, output: JobOutput) {
        self.scripted
            .borrow_mut()
            .entry(kind)
            .or_default()
            .push_back((state, output, None));
        self.cuts
            .borrow_mut()
            .entry(kind)
            .or_default()
            .push_back(false);
    }

    /// Cut the next unscripted job of `kind` short, as a restart, a kill or
    /// a lost worker does: it fails with no end recorded.
    pub fn script_cut(&self, kind: JobKind) {
        self.script(kind, JobState::Failed, JobOutput::None);
        if let Some(last) = self
            .cuts
            .borrow_mut()
            .get_mut(&kind)
            .and_then(|c| c.back_mut())
        {
            *last = true;
        }
    }

    /// Cut the next unscripted job of `kind` short as a supervisor that died
    /// with no `exit` does: the runner records it `lost` (D-883-1).
    pub fn script_lost(&self, kind: JobKind) {
        self.script_cut(kind);
        self.lost_kinds.borrow_mut().insert(kind);
    }

    /// Make the next `result` fail with `error` and lose its job: `find`
    /// returns none for it from then on.
    pub fn lose_next_result(&self, error: &str) {
        *self.lose_result.borrow_mut() = Some(error.to_string());
    }

    /// [`FakeJobRunner::script`] with the job's final text: its log is a file
    /// holding `text`, as the live runner's is.
    pub fn script_text(&self, kind: JobKind, state: JobState, output: JobOutput, text: &str) {
        self.scripted
            .borrow_mut()
            .entry(kind)
            .or_default()
            .push_back((state, output, Some(text.to_string())));
        self.cuts
            .borrow_mut()
            .entry(kind)
            .or_default()
            .push_back(false);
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

    /// The session id of every session asked to stop, oldest first.
    pub fn stopped_sessions(&self) -> Vec<String> {
        self.session_stops.borrow().clone()
    }

    /// Say what every stop of a session answers from now on; by default it
    /// stops and reports no tokens.
    pub fn use_session_stop(&self, stop: SessionStop) {
        *self.session_stop.borrow_mut() = Some(stop);
    }

    /// Run the next jobs' role on another machine, whose runner says `target`.
    #[cfg(test)]
    pub(crate) fn place_on(&self, target: TargetTool) {
        *self.target.borrow_mut() = Some(target);
    }

    /// Make every ask of another machine's runner fail with `why`.
    #[cfg(test)]
    pub(crate) fn unaskable(&self, why: &str) {
        self.unaskable_by("", why);
    }

    /// [`FakeJobRunner::unaskable`] for the keys that end in `end` alone.
    #[cfg(test)]
    pub(crate) fn unaskable_by(&self, end: &str, why: &str) {
        *self.unaskable.borrow_mut() = Some((end.to_string(), why.to_string()));
    }

    /// Make another machine's runner answer every ask about a check with
    /// `state`, or fail with its error.
    #[cfg(test)]
    pub(crate) fn target_checks_say(&self, state: Result<TargetCheck, &str>) {
        *self.target_check.borrow_mut() = Some(state.map_err(str::to_string));
    }

    /// The attempts at a check asked of another machine's runner, in order.
    #[cfg(test)]
    pub(crate) fn target_checks(&self) -> Vec<(String, String, String)> {
        self.target_checks.borrow().clone()
    }

    /// Say whether the host of a new job cannot be reached.
    #[cfg(test)]
    pub(crate) fn unreachable(&self, gone: bool) {
        self.unreachable.set(gone);
    }

    /// Say that every ended job can be resumed from now on.
    pub fn resumable(&self) {
        self.resumable.set(true);
    }

    /// Say that a job cut short left no session to resume.
    pub fn cuts_unresumable(&self) {
        self.cuts_unresumable.set(true);
    }

    /// Make every resume fail at once, though the job can be resumed.
    pub fn refuse_resumes(&self) {
        self.resume_refused.set(true);
    }

    /// Say that the job `handle` was last run by its harness at `at`.
    #[cfg(test)]
    pub(crate) fn finish_at(&self, handle: &str, at: crate::types::Timestamp) {
        self.finished.borrow_mut().insert(handle.to_string(), at);
    }

    /// Say that the harness serving a model is no longer the one the ended
    /// jobs ran in.
    pub fn change_harness(&self) {
        self.harness_changed.set(true);
    }

    /// The job each resume went on from, and its prompt, oldest first.
    pub fn resumed(&self) -> Vec<(JobHandle, String)> {
        self.resumed.borrow().clone()
    }

    /// The spec each resume was given, oldest first.
    pub fn resumed_specs(&self) -> Vec<JobSpec> {
        self.resumed_specs.borrow().clone()
    }

    /// The harness session the job `handle` ran in.
    pub(crate) fn session_of(&self, handle: &str) -> Option<String> {
        self.sessions.borrow().get(handle).cloned()
    }

    /// Make the host know a job under `key` that never started here, as a
    /// job a restart left: `find` gives it.
    pub fn know(&self, key: &str) {
        self.keys.borrow_mut().push(key.to_string());
    }

    /// Make the next `stop` fail, as a job that will not end would.
    pub fn fail_next_stop(&self) {
        self.fail_stop.set(true);
    }

    /// Run `hook` at each `stop`, so a test can see what came after it.
    pub fn on_stop(&self, hook: impl Fn() + Send + 'static) {
        *self.on_stop.borrow_mut() = Some(Box::new(hook));
    }

    /// Run `hook` at each `resume`, before the job launches, so a test can
    /// see what the store held when the resumed process could first run.
    #[cfg(test)]
    pub(crate) fn on_resume(&self, hook: impl Fn() + Send + 'static) {
        *self.on_resume.borrow_mut() = Some(Box::new(hook));
    }

    /// Make the next `wait_for` run `ended`, then fail, as a host that lost
    /// the job does once yardd has ended it.
    pub fn fail_next_wait(&self, ended: impl FnOnce() + Send + 'static) {
        *self.fail_wait.borrow_mut() = Some(Box::new(ended));
    }

    /// Make the next `wait_for` fail with `error` and lose its job: no
    /// supervisor runs it, so `find` returns none for it from then on.
    pub fn lose_next_wait(&self, error: &str) {
        *self.lose_wait.borrow_mut() = Some(error.to_string());
    }

    /// Make one `wait_for`, after `skip` more, fail as a worker that
    /// dropped while its job ran.
    pub fn drop_host_after_waits(&self, skip: u32) {
        self.host_drop.set(Some(skip));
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

    fn begin(
        &self,
        key: &str,
        spec: &JobSpec,
        from: Option<&JobHandle>,
    ) -> Result<JobHandle, PortError> {
        self.keys.borrow_mut().push(key.to_string());
        if let Some(events) = self
            .session_scripts
            .borrow_mut()
            .get_mut(&spec.kind)
            .and_then(VecDeque::pop_front)
        {
            self.session_events
                .borrow_mut()
                .insert(key.to_string(), events);
        }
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
        let cut = self
            .cuts
            .borrow_mut()
            .get_mut(&spec.kind)
            .and_then(VecDeque::pop_front)
            .unwrap_or(false);
        let mut jobs = self.jobs.borrow_mut();
        jobs.push((spec.clone(), (state, output, log)));
        let handle = format!("job-{}", jobs.len());
        if let Some(clock) = self.limits.borrow().as_ref() {
            self.began.borrow_mut().insert(handle.clone(), clock.now());
        }
        if cut {
            self.cut.borrow_mut().insert(handle.clone());
            if self.lost_kinds.borrow().contains(&spec.kind) {
                self.lost_cuts.borrow_mut().insert(handle.clone());
            }
        }
        let session = match from {
            Some(from) => self.sessions.borrow().get(&from.0).cloned(),
            None => None,
        };
        let session = session.unwrap_or_else(|| format!("session-{}", jobs.len()));
        self.sessions.borrow_mut().insert(handle.clone(), session);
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

impl FakeJobRunner {
    /// Have a slot order that keeps a build slot for each ticket that waits
    /// for one, or for none.
    pub fn keep_slots(&self, keeps: bool) {
        self.keep_slot.set(Some(keeps));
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
            blocks_main: Vec::new(),
            findings: Vec::new(),
            notes: Vec::new(),
        },
        JobKind::Verify => JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open: Vec::new(),
            blocks_main: Vec::new(),
            new: Vec::new(),
            surveyor: Vec::new(),
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
            failed: Vec::new(),
        },
        JobKind::Questions => JobOutput::Questions {
            questions: Vec::new(),
            description: Default::default(),
            warning: None,
            estimate: None,
            split: Vec::new(),
        },
        JobKind::Diagnose => JobOutput::Diagnosis(super::Diagnosis::Confirmed {
            file: "src/lib.rs".to_string(),
            line: 1,
            test: Some("lib::reproduces".to_string()),
            command: None,
            local: true,
            ci_job: None,
            host: None,
            written: false,
            test_patch: None,
        }),
        JobKind::Plan => JobOutput::Plan {
            plan: "Change src/lib.rs; test it in tests/lib.rs.".to_string(),
        },
        JobKind::PlanVerify => JobOutput::PlanVerify {
            findings: Vec::new(),
        },
        _ => JobOutput::None,
    }
}

impl JobRunner for FakeJobRunner {
    fn ended_session_events(
        &self,
        key: &str,
        from: u64,
    ) -> Result<Option<(Vec<serde_json::Value>, bool)>, PortError> {
        let sessions = self.session_events.borrow();
        Ok(sessions
            .get(key)
            .map(|events| (events.iter().skip(from as usize).cloned().collect(), true)))
    }

    fn keep_slot(&self, _: &str, _: &JobSpec) -> Option<bool> {
        self.keep_slot.get()
    }

    fn ready(&self, _key: &str) -> Result<(), PortError> {
        match self.unreachable.get() {
            true => Err(PortError::Failed {
                port: "job_runner",
                message: "the runner of account surveyor cannot be reached".to_string(),
            }),
            false => Ok(()),
        }
    }

    fn target_tool(&self, key: &str, _: &str, _: &str) -> Result<Option<TargetTool>, PortError> {
        match self.unaskable.borrow().clone() {
            Some((end, message)) if key.ends_with(&end) => Err(PortError::Failed {
                port: "job runner",
                message,
            }),
            _ => Ok(self.target.borrow().clone()),
        }
    }

    fn target_check(
        &self,
        _: &str,
        harness: &str,
        _: &str,
        version: &str,
        run: &str,
    ) -> Result<TargetCheck, PortError> {
        self.target_checks.borrow_mut().push((
            harness.to_string(),
            version.to_string(),
            run.to_string(),
        ));
        let said = self.target_check.borrow().clone();
        said.unwrap_or(Ok(TargetCheck::Running))
            .map_err(|message| PortError::Failed {
                port: "job runner",
                message,
            })
    }

    fn awaits_test(&self, job: &JobHandle) -> bool {
        self.awaiting_tests.borrow().contains(&job.0)
    }

    fn test_slot_of(&self, job: &JobHandle) -> Option<u32> {
        self.test_halves.borrow().get(&job.0).copied()
    }

    fn reads_result(&self, kind: JobKind) -> bool {
        !self.unread.borrow().contains(&kind)
    }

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
        self.pick_models.borrow_mut().push((spec.kind, spec.models));
        let lists = self.lists.borrow();
        let walked = super::pin::walked(spec, |tier| {
            lists.get(&(spec.kind, tier)).map(Vec::as_slice)
        });
        if let Some((list, spec)) = walked {
            let refused = self.refused.borrow();
            return Some(live::pick_refused(&list, &spec, |entry| {
                entry.harness.clone().filter(|name| refused.contains(name))
            }));
        }
        let chosen = self.models.borrow().get(&spec.kind).cloned()?;
        Some(Pick {
            paces: Vec::new(),
            chosen: Some(chosen),
            skipped: Vec::new(),
            list: Vec::new(),
            marked: Vec::new(),
            harness_gap: false,
        })
    }

    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        match self.fail_start.take() {
            None => self.begin(key, spec, None),
            Some(launched) => {
                if launched {
                    self.begin(key, spec, None)?;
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
        self.resumable.get()
            && self.job(job).is_ok()
            && !(self.cuts_unresumable.get() && self.cut.borrow().contains(&job.0))
    }

    fn recorded_lost(&self, job: &JobHandle) -> bool {
        self.lost_cuts.borrow().contains(&job.0)
    }

    fn same_harness(&self, _job: &JobHandle, _model: &str) -> bool {
        !self.harness_changed.get()
    }

    fn finished_at(&self, job: &JobHandle) -> Option<crate::types::Timestamp> {
        self.finished.borrow().get(&job.0).copied()
    }

    /// A resume ends as a started job does: as the kind's next scripted job.
    fn resume(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        if let Some(hook) = self.on_resume.borrow().as_ref() {
            hook();
        }
        if !self.can_resume(from) || self.resume_refused.get() {
            return Err(PortError::Failed {
                port: "job_runner",
                message: format!("job {} cannot be resumed", from.0),
            });
        }
        self.resumed
            .borrow_mut()
            .push((from.clone(), prompt.to_string()));
        self.resumed_specs.borrow_mut().push(spec.clone());
        self.begin(key, spec, Some(from))
    }

    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        let keys = self.keys.borrow();
        let index = keys.iter().position(|known| known == key);
        let found = index.map(|index| JobHandle(format!("job-{}", index + 1)));
        Ok(found.filter(|handle| !self.lost.borrow().contains(&handle.0)))
    }

    fn stop(&self, key: &str) -> Result<(), PortError> {
        if let Some(hook) = self.on_stop.borrow().as_ref() {
            hook();
        }
        if self.fail_stop.replace(false) {
            return Err(PortError::Failed {
                port: "job_runner",
                message: format!("job {key} still runs"),
            });
        }
        self.stopped.borrow_mut().push(key.to_string());
        Ok(())
    }

    /// The job's key is kept with those `stop` stopped, and
    /// the hook of a `stop` runs.
    fn stop_session(
        &self,
        job: &JobHandle,
        session: &str,
        _: Duration,
    ) -> Result<SessionStop, PortError> {
        if let Some(hook) = self.on_stop.borrow().as_ref() {
            hook();
        }
        self.stopped.borrow_mut().push(job.0.clone());
        self.session_stops.borrow_mut().push(session.to_string());
        Ok(self.session_stop.borrow().clone().unwrap_or(SessionStop {
            stopped: true,
            ..SessionStop::default()
        }))
    }

    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        Ok(self.job(job)?.0)
    }

    fn wait_for(&self, job: &JobHandle, _: Duration) -> Result<Option<JobState>, PortError> {
        match self.host_drop.take() {
            Some(0) => {
                return Err(PortError::HostDown {
                    host: "mac".to_string(),
                });
            }
            Some(skip) => self.host_drop.set(Some(skip - 1)),
            None => {}
        }
        if let Some(ended) = self.fail_wait.borrow_mut().take() {
            ended();
            return Err(PortError::Failed {
                port: "job_runner",
                message: "no such file or directory".to_string(),
            });
        }
        if let Some(message) = self.lose_wait.borrow_mut().take() {
            self.lost.borrow_mut().insert(job.0.clone());
            return Err(PortError::Failed {
                port: "job_runner",
                message,
            });
        }
        if self.slow_waits.get() > 0 {
            self.slow_waits.set(self.slow_waits.get() - 1);
            return Ok(None);
        }
        match self.held.get() || self.held_jobs.borrow().contains(&job.0) {
            true if self.past_limit(&job.0)? => Ok(Some(JobState::Failed)),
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

    fn hub_answers(&self, job: &JobHandle, within: Duration) -> Result<bool, PortError> {
        let _ = job;
        self.hub_bounds.borrow_mut().push(within);
        if let Some((clock, takes)) = self.hub_ask_takes.borrow().as_ref() {
            clock.sleep(*takes);
        }
        let down = self.hub_down.get();
        self.hub_down.set(down.saturating_sub(1));
        Ok(down == 0)
    }

    fn compactions_confirmed(
        &self,
        job: &JobHandle,
        ended: bool,
    ) -> Result<Option<u32>, PortError> {
        let _ = job;
        Ok(match ended {
            true => self
                .confirmed
                .get()
                .or((self.pending.get() > 0).then_some(0))
                .map(|seen| seen + self.pending.get()),
            false => self.confirmed.get(),
        })
    }

    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        if self.fail_result.replace(false) {
            return Err(PortError::Failed {
                port: "job_runner",
                message: "the worker dropped".to_string(),
            });
        }
        if let Some(message) = self.lose_result.borrow_mut().take() {
            self.lost.borrow_mut().insert(job.0.clone());
            return Err(PortError::Failed {
                port: "job_runner",
                message,
            });
        }
        let (_, output, log) = self.job(job)?;
        let mut usage = self.usage.borrow().clone();
        if self.resumable.get() && usage.session_id.is_none() {
            usage.session_id = self.session_of(&job.0);
        }
        Ok(JobResult {
            log: log.unwrap_or_else(|| format!("logs/{}.log", job.0)),
            tokens: self.tokens.get(),
            usage,
            output,
            errors: self.error_files.borrow().get(&job.0).cloned(),
            cut: self.cut.borrow().contains(&job.0),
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
