//! The fake GitHub: PRs, checks, runs, reviews and issues held in memory, that a
//! test sets and reads.
//!
//! Edit it for: A change to the `GitHub` port, in the same PR as `mod.rs`, or a
//! new state a test needs to stage.

use std::cell::{Cell, RefCell};

use super::{
    ActiveRun, ArtifactFiles, BaseCi, Check, CheckState, CommentWrite, CommitRun, ExternalIssue,
    FailedLog, FailedRuns, FinishedMainRun, GitHub, Issue, IssueClose, IssueComment, IssueState,
    IssueWrite, JobFailure, Mergeable, NewIssue, OpenPr, OpenPull, PolledIssue, PrSnapshot,
    PrState, Rerun, Reruns, ReviewStatus, RunAttempt, RunJob, Squash, WorkflowRun,
};
use crate::ports::PortError;
use crate::types::{CommitSha, IssueNumber, PrNumber, Timestamp};

/// The login the fake's own issues carry.
pub(crate) const OWN_LOGIN: &str = "yard-agents[bot]";

/// Each run [`FakeCodeHost`] cancelled or reran, oldest first.
type RunActs = Vec<(&'static str, RunAttempt)>;

/// GitHub held in memory. A PR opens with one check, `ci`, passing unless a
/// test says otherwise with [`FakeCodeHost::open_with`], unless the
/// branch already has an open PR, which is returned instead; a test
/// changes what later reads see with [`FakeCodeHost::set_pr`]. Like the real
/// ruleset, `merge` refuses a head with no approved review status, and one
/// where a check named by [`FakeCodeHost::require_check`] is not passing; a
/// check nobody requires may be red. Like the API, a moved head and an
/// unmergeable PR are different errors.
pub struct FakeCodeHost {
    main_verdict_runs: super::main_run_cache::MainRunCache,
    main_state: super::main_state_cache::MainStateCache,
    opened: RefCell<Vec<OpenPr>>,
    bodies: RefCell<Vec<(PrNumber, String)>>,
    titles: RefCell<Vec<(PrNumber, String)>>,
    squashes: RefCell<Vec<(PrNumber, Squash)>>,
    /// `"write"` for each PR title or body set and `"base"` for each base
    /// read, in call order.
    order: RefCell<Vec<&'static str>>,
    /// The name of each read a brief's texts can be written from, in call
    /// order.
    brief_reads: RefCell<Vec<&'static str>>,
    prs: RefCell<Vec<PrSnapshot>>,
    pr_created: RefCell<Vec<Option<Timestamp>>>,
    statuses: RefCell<Vec<(CommitSha, ReviewStatus)>>,
    comments: RefCell<Vec<(IssueNumber, String)>>,
    closed: RefCell<Vec<(IssueNumber, IssueClose)>>,
    pr_comments: RefCell<Vec<(PrNumber, String)>>,
    fail_close: Cell<bool>,
    fail_upsert: Cell<bool>,
    fail_body: Cell<bool>,
    fail_remove_label: Cell<bool>,
    before_open: RefCell<Option<Box<dyn FnOnce() + Send>>>,
    before_merge: RefCell<Option<Box<dyn FnOnce() + Send>>>,
    /// Whether the merge call that runs `before_merge` waits for the merge
    /// lock's keeper to give up the lock.
    await_loss: Cell<bool>,
    merge_on_close: Cell<bool>,
    die_after_merge: Cell<bool>,
    /// Whether merges are refused as for a PR that changes a workflow file.
    refuse_workflow: Cell<bool>,
    /// How the next merge call times out: the state it leaves the PR in,
    /// and how many PR reads after it fail.
    merge_times_out: Cell<Option<(PrState, u32)>>,
    /// Run before every PR read, answered or not.
    on_read: RefCell<Option<Box<dyn FnMut() + Send>>>,
    /// How many of the next PR reads fail, as GitHub not answering does.
    read_failures: Cell<u32>,
    /// How many PR reads were asked, answered or not.
    pr_reads: Cell<u32>,
    /// What each PR read costs on `read_clock`, set by `reads_take`.
    read_cost: Cell<std::time::Duration>,
    read_clock: RefCell<Option<std::sync::Arc<dyn crate::ports::clock::Clock>>>,
    /// The `within` of each bounded PR read, oldest first.
    read_limits: RefCell<Vec<std::time::Duration>>,
    die_after_rerun: Cell<bool>,
    fail_before_rerun: Cell<bool>,
    refused_run: RefCell<Option<(i64, String)>>,
    die_after_create: Cell<bool>,
    failed_tests: RefCell<Vec<(CommitSha, Vec<String>)>>,
    failed_logs: RefCell<Vec<(CommitSha, FailedLog)>>,
    job_failures: RefCell<Vec<(CommitSha, JobFailure)>>,
    reruns: RefCell<Vec<CommitSha>>,
    /// The runs still going, for [`GitHub::ended_runs`].
    going_runs: RefCell<Vec<(CommitSha, i64)>>,
    extra_runs: RefCell<Vec<(CommitSha, RunAttempt, bool)>>,
    /// What [`GitHub::active_runs`] lists, and each run cancelled or rerun.
    fix_runs: RefCell<(Vec<ActiveRun>, RunActs)>,
    next_rerun: RefCell<Option<Rerun>>,
    base: Cell<BaseCi>,
    /// What [`GitHub::base_failed`] and [`GitHub::base_head`] answer.
    base_failed: RefCell<(Option<CommitSha>, Vec<Check>)>,
    /// What [`GitHub::last_finished_run`] answers.
    last_finished: RefCell<Option<Vec<FinishedMainRun>>>,
    /// Heads [`GitHub::base_head`] answers first, one per call, before the
    /// one `set_main_red` gave.
    base_heads: RefCell<std::collections::VecDeque<Option<CommitSha>>>,
    opens_with: Cell<CheckState>,
    required: RefCell<Vec<String>>,
    issues: RefCell<Vec<Issue>>,
    issue_comments: RefCell<Vec<(IssueNumber, IssueComment)>>,
    /// Other repos' issues, and every read of one as `(as_repo, name)`.
    externals: RefCell<Vec<(String, ExternalIssue)>>,
    external_reads: RefCell<Vec<(String, String)>>,
    issue_states: RefCell<Vec<(IssueNumber, IssueState)>>,
    /// Who closed an issue, as GitHub names them.
    closers: RefCell<Vec<(IssueNumber, String)>>,
    /// When each issue last changed, by a count every change raises.
    updated: RefCell<Vec<(IssueNumber, u64)>>,
    changes: Cell<u64>,
    /// When the changes made from now on happened, once [`FakeCodeHost::set_time`]
    /// says, and the `updated_at` of each change made since.
    time: RefCell<Option<String>>,
    times: RefCell<Vec<(u64, String)>>,
    /// Every [`GitHub::issue_comments`] call, and the issue whose call fails.
    comment_reads: RefCell<Vec<IssueNumber>>,
    failing_comments: Cell<Option<IssueNumber>>,
    issue_writes: RefCell<Vec<(IssueNumber, IssueWrite)>>,
    /// Each milestone's title and whether it is closed.
    milestones: RefCell<std::collections::BTreeMap<String, bool>>,
    milestone_writes: RefCell<Vec<(String, bool)>>,
    /// What [`GitHub::held_tokens`] answers.
    held: RefCell<Vec<String>>,
    /// The repos that allow auto-merge, as [`GitHub::allows_auto_merge`]
    /// answers.
    auto_merge: RefCell<Vec<String>>,
    /// The issues [`GitHub::reopen_issue`] opened, in order.
    reopened: RefCell<Vec<IssueNumber>>,
    /// What [`GitHub::base_runs_since`] answers; `None` fails.
    base_runs: Cell<Option<u32>>,
    /// Each `since` [`GitHub::base_runs_since`] was asked with.
    base_runs_asked: RefCell<Vec<Timestamp>>,
    /// Main's commits, newest first, with the CI each reads, as
    /// [`GitHub::base_commits`] and [`GitHub::commit_ci`] answer.
    history: RefCell<Vec<(CommitSha, super::CommitCi)>>,
    /// main's history once the next `base_commits` read has answered.
    history_next: RefCell<Option<Vec<(CommitSha, super::CommitCi)>>>,
    on_history_read: RefCell<Option<(u32, HistoryChange)>>,
    /// The checks [`GitHub::commit_failed`] answers, by commit.
    commit_failed: RefCell<Vec<(CommitSha, Vec<Check>)>>,
    /// The commits and check names [`GitHub::commit_check_passed`] denies.
    check_unpassed: RefCell<Vec<(String, String)>>,
    /// The runs [`GitHub::workflow_runs`] lists, each with its workflow.
    workflow_runs: RefCell<Vec<(String, WorkflowRun)>>,
    /// The releases, each with the commits its tag contains.
    releases: RefCell<Vec<(super::Release, Vec<String>)>>,
    /// The jobs [`GitHub::run_jobs`] answers, by run and attempt.
    run_jobs: RefCell<Vec<(RunAttempt, Vec<RunJob>)>>,
    /// Whether both reads fail, as GitHub not answering does.
    fail_workflow_reads: Cell<bool>,
    fail_log_reads: Cell<u32>,
    fail_cancel: Cell<bool>,
    lose_cancel_answer: Cell<bool>,
    lose_rerun_answer: Cell<bool>,
    cancels_attempt: Cell<Option<u32>>,
    before_cancel: RefCell<Option<Box<dyn Fn() + Send>>>,
    /// How many times either read was asked.
    workflow_reads: Cell<u32>,
    /// The PRs [`GitHub::mark_ready`] marked ready, in order.
    marked_ready: RefCell<Vec<PrNumber>>,
    /// How the next [`GitHub::mark_ready`] calls fail, one per call.
    ready_failures: RefCell<std::collections::VecDeque<ReadyFailure>>,
    /// The runs [`GitHub::commit_runs`] lists, by commit.
    commit_runs: RefCell<Vec<(String, CommitRun)>>,
    /// Number of run-list reads per commit.
    commit_run_reads: RefCell<std::collections::BTreeMap<String, usize>>,
    /// The artifacts [`GitHub::run_artifact`] answers, by run and name.
    artifacts: RefCell<Vec<(RunAttempt, String, ArtifactFiles)>>,
    /// How many artifacts were downloaded.
    artifact_reads: Cell<u32>,
    /// Each `yard/ci` status posted: commit, state, description.
    ci_statuses: RefCell<Vec<(CommitSha, String, String)>>,
    /// The PRs [`GitHub::open_prs`] lists, by base branch.
    open_pulls: RefCell<Vec<(String, OpenPull)>>,
}

/// How [`FakeCodeHost::fail_next_ready`] makes a `mark_ready` call fail.
/// A change to the fake's state made after a numbered read of main's history.
type HistoryChange = Box<dyn FnOnce(&FakeCodeHost) + Send>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadyFailure {
    /// GitHub did not answer, as a 5xx or a timeout.
    Transient,
    /// GitHub refused, as a 403 does.
    Refused,
}

fn failed(message: String) -> PortError {
    PortError::Failed {
        port: "github",
        message,
    }
}

impl FakeCodeHost {
    pub fn new() -> FakeCodeHost {
        FakeCodeHost {
            main_verdict_runs: Default::default(),
            main_state: Default::default(),
            opened: RefCell::new(Vec::new()),
            bodies: RefCell::new(Vec::new()),
            titles: RefCell::new(Vec::new()),
            squashes: RefCell::new(Vec::new()),
            order: RefCell::new(Vec::new()),
            brief_reads: Default::default(),
            prs: RefCell::new(Vec::new()),
            pr_created: RefCell::new(Vec::new()),
            statuses: RefCell::new(Vec::new()),
            comments: RefCell::new(Vec::new()),
            closed: RefCell::new(Vec::new()),
            pr_comments: RefCell::new(Vec::new()),
            fail_close: Cell::new(false),
            fail_upsert: Cell::new(false),
            fail_body: Cell::new(false),
            fail_remove_label: Cell::new(false),
            before_open: RefCell::new(None),
            before_merge: RefCell::new(None),
            await_loss: Cell::new(false),
            merge_on_close: Cell::new(false),
            die_after_merge: Cell::new(false),
            refuse_workflow: Cell::new(false),
            merge_times_out: Cell::new(None),
            on_read: RefCell::new(None),
            read_failures: Cell::new(0),
            pr_reads: Cell::new(0),
            read_cost: Cell::new(std::time::Duration::ZERO),
            read_clock: RefCell::new(None),
            read_limits: RefCell::new(Vec::new()),
            die_after_rerun: Cell::new(false),
            fail_before_rerun: Cell::new(false),
            refused_run: RefCell::new(None),
            die_after_create: Cell::new(false),
            failed_tests: RefCell::new(Vec::new()),
            failed_logs: RefCell::new(Vec::new()),
            job_failures: RefCell::new(Vec::new()),
            going_runs: RefCell::new(Vec::new()),
            reruns: RefCell::new(Vec::new()),
            extra_runs: RefCell::new(Vec::new()),
            fix_runs: RefCell::new((Vec::new(), Vec::new())),
            next_rerun: RefCell::new(None),
            base: Cell::new(BaseCi::Green),
            base_failed: RefCell::new((None, Vec::new())),
            last_finished: RefCell::new(None),
            base_heads: RefCell::new(Default::default()),
            opens_with: Cell::new(CheckState::Passed),
            required: RefCell::new(Vec::new()),
            issues: RefCell::new(Vec::new()),
            issue_comments: RefCell::new(Vec::new()),
            externals: RefCell::new(Vec::new()),
            external_reads: RefCell::new(Vec::new()),
            issue_states: RefCell::new(Vec::new()),
            closers: RefCell::new(Vec::new()),
            updated: RefCell::new(Vec::new()),
            changes: Cell::new(0),
            time: RefCell::new(None),
            times: RefCell::new(Vec::new()),
            comment_reads: RefCell::new(Vec::new()),
            failing_comments: Cell::new(None),
            issue_writes: RefCell::new(Vec::new()),
            milestones: Default::default(),
            milestone_writes: RefCell::new(Vec::new()),
            held: RefCell::new(Vec::new()),
            auto_merge: RefCell::new(Vec::new()),
            reopened: RefCell::new(Vec::new()),
            base_runs: Cell::new(Some(0)),
            base_runs_asked: RefCell::new(Vec::new()),
            history: RefCell::new(Vec::new()),
            history_next: RefCell::new(None),
            on_history_read: RefCell::new(None),
            commit_failed: RefCell::new(Vec::new()),
            check_unpassed: RefCell::new(Vec::new()),
            workflow_runs: RefCell::new(Vec::new()),
            releases: RefCell::new(Vec::new()),
            run_jobs: RefCell::new(Vec::new()),
            fail_workflow_reads: Cell::new(false),
            fail_log_reads: Cell::new(0),
            fail_cancel: Cell::new(false),
            lose_cancel_answer: Cell::new(false),
            lose_rerun_answer: Cell::new(false),
            cancels_attempt: Cell::new(None),
            before_cancel: RefCell::new(None),
            workflow_reads: Cell::new(0),
            marked_ready: RefCell::new(Vec::new()),
            ready_failures: RefCell::new(Default::default()),
            commit_runs: RefCell::new(Vec::new()),
            commit_run_reads: RefCell::new(Default::default()),
            artifacts: RefCell::new(Vec::new()),
            artifact_reads: Cell::new(0),
            ci_statuses: RefCell::new(Vec::new()),
            open_pulls: RefCell::new(Vec::new()),
        }
    }

    /// List `pull` among the open PRs against `base`, replacing one with
    /// its number.
    pub fn put_open_pull(&self, base: &str, pull: OpenPull) {
        let mut pulls = self.open_pulls.borrow_mut();
        pulls.retain(|(_, listed)| listed.number != pull.number);
        pulls.push((base.to_string(), pull));
    }

    /// Number of times a commit's runs were listed.
    pub fn commit_run_reads(&self, commit: &str) -> usize {
        self.commit_run_reads
            .borrow()
            .get(commit)
            .copied()
            .unwrap_or(0)
    }

    /// Add a run on `commit`, or replace the one with its run id.
    pub fn put_commit_run(&self, commit: &str, run: CommitRun) {
        let mut runs = self.commit_runs.borrow_mut();
        runs.retain(|(on, listed)| !(on == commit && listed.run.run == run.run.run));
        runs.push((commit.to_string(), run));
    }

    /// The artifact `name` that attempt `run` uploaded: its files, by name.
    pub fn put_artifact(&self, run: RunAttempt, name: &str, files: &[(&str, &str)]) {
        let files = files
            .iter()
            .map(|(file, text)| (file.to_string(), text.to_string()))
            .collect();
        let mut all = self.artifacts.borrow_mut();
        all.retain(|(id, listed, _)| !(*id == run && listed == name));
        all.push((run, name.to_string(), files));
    }

    /// How many artifacts were downloaded so far.
    pub fn artifact_reads(&self) -> u32 {
        self.artifact_reads.get()
    }

    /// Every `yard/ci` status posted so far, oldest first.
    pub fn ci_statuses(&self) -> Vec<(CommitSha, String, String)> {
        self.ci_statuses.borrow().clone()
    }

    /// Make the next `mark_ready` call fail as `failure`; queued calls fail
    /// in order.
    pub fn fail_next_ready(&self, failure: ReadyFailure) {
        self.ready_failures.borrow_mut().push_back(failure);
    }

    /// Every PR marked ready so far, in order.
    pub fn marked_ready(&self) -> Vec<PrNumber> {
        self.marked_ready.borrow().clone()
    }

    /// Whether `pr` is a draft now: opened as one and not marked ready.
    pub fn is_draft(&self, pr: PrNumber) -> bool {
        let opened = self.opened.borrow();
        let opened_draft = usize::try_from(pr.0 - 1)
            .ok()
            .and_then(|index| opened.get(index))
            .is_some_and(|request| request.draft);
        opened_draft && !self.marked_ready.borrow().contains(&pr)
    }

    /// Add run `run` of `workflow`, or replace the one with its id: a run
    /// that completes or is rerun is the same run, changed.
    pub fn put_workflow_run(&self, workflow: &str, run: WorkflowRun) {
        let mut runs = self.workflow_runs.borrow_mut();
        runs.retain(|(_, listed)| listed.id != run.id);
        runs.push((workflow.to_string(), run));
    }

    /// Publish `release`, whose tag's history holds `commits`, in place of the
    /// one with its tag.
    pub fn put_release(&self, release: super::Release, commits: &[&str]) {
        let commits = commits.iter().map(|commit| commit.to_string()).collect();
        let mut releases = self.releases.borrow_mut();
        releases.retain(|(listed, _)| listed.tag != release.tag);
        releases.push((release, commits));
    }

    /// The runs in progress [`GitHub::active_runs`] lists.
    pub fn set_active_runs(&self, runs: Vec<ActiveRun>) {
        self.fix_runs.borrow_mut().0 = runs;
    }

    /// Each run cancelled (`"cancel"`) or rerun (`"rerun"`), in order.
    pub fn run_acts(&self) -> RunActs {
        self.fix_runs.borrow().1.clone()
    }

    /// What [`GitHub::run_jobs`] answers for `run`.
    pub fn set_run_jobs(&self, run: RunAttempt, jobs: &[(&str, &str)]) {
        let jobs = jobs
            .iter()
            .map(|(name, conclusion)| RunJob {
                name: name.to_string(),
                conclusion: Some(conclusion.to_string()),
                seconds: 0,
            })
            .collect();
        let mut all = self.run_jobs.borrow_mut();
        all.retain(|(listed, _)| *listed != run);
        all.push((run, jobs));
    }

    /// Set how long each job of `run` ran, in seconds.
    pub fn set_run_job_seconds(&self, run: RunAttempt, seconds: u64) {
        let mut all = self.run_jobs.borrow_mut();
        for (listed, jobs) in all.iter_mut() {
            if *listed == run {
                jobs.iter_mut().for_each(|job| job.seconds = seconds);
            }
        }
    }

    /// Make [`GitHub::workflow_runs`] and [`GitHub::run_jobs`] fail, or
    /// answer again.
    /// Run `hook` as [`GitHub::cancel_run`] is called, before it acts.
    pub fn before_cancel(&self, hook: impl Fn() + Send + 'static) {
        *self.before_cancel.borrow_mut() = Some(Box::new(hook));
    }

    /// Make [`GitHub::cancel_run`] cancel attempt `attempt` of the run it is
    /// asked for: the run was rerun after it was listed.
    pub fn cancel_attempt(&self, attempt: u32) {
        self.cancels_attempt.set(Some(attempt));
    }

    /// Refuse a cancel with a definite client error, or answer normally.
    pub fn fail_cancel(&self, fail: bool) {
        self.fail_cancel.set(fail);
    }

    /// Accept the next cancel, but lose its answer.
    pub fn lose_cancel_answer(&self) {
        self.lose_cancel_answer.set(true);
    }

    /// Accept the next rerun, advance its attempt, but lose its answer.
    pub fn lose_rerun_answer(&self) {
        self.lose_rerun_answer.set(true);
    }

    /// Make the next `times` calls of [`GitHub::failed_logs`] fail.
    pub fn fail_log_reads(&self, times: u32) {
        self.fail_log_reads.set(times);
    }

    pub fn fail_workflow_reads(&self, fail: bool) {
        self.fail_workflow_reads.set(fail);
    }

    /// How many times [`GitHub::workflow_runs`] or [`GitHub::run_jobs`] was
    /// asked.
    pub fn workflow_reads(&self) -> u32 {
        self.workflow_reads.get()
    }

    /// The issues yard opened again, in order.
    #[cfg(test)]
    pub(crate) fn reopened(&self) -> Vec<IssueNumber> {
        self.reopened.borrow().clone()
    }

    /// What `base_runs_since` answers from now on; `None` fails.
    #[cfg(test)]
    pub(crate) fn set_base_runs(&self, runs: Option<u32>) {
        self.base_runs.set(runs);
    }

    /// Each `since` `base_runs_since` was asked with, in order.
    #[cfg(test)]
    pub(crate) fn base_runs_asked(&self) -> Vec<Timestamp> {
        self.base_runs_asked.borrow().clone()
    }

    /// Mark `issue` changed now, as GitHub moves its `updated_at`.
    fn touch(&self, issue: IssueNumber) {
        let now = self.changes.get() + 1;
        self.changes.set(now);
        if let Some(time) = self.time.borrow().clone() {
            self.times.borrow_mut().push((now, time));
        }
        let mut updated = self.updated.borrow_mut();
        updated.retain(|(n, _)| *n != issue);
        updated.push((issue, now));
    }

    /// Date the changes made from now on: their `updated_at` is `at`, as
    /// GitHub writes it, not the change count.
    #[cfg(test)]
    pub(crate) fn set_time(&self, at: Timestamp) {
        *self.time.borrow_mut() = Some(crate::store::github_time(at));
    }

    /// The issue of every [`GitHub::issue_comments`] call so far, in order.
    #[cfg(test)]
    pub(crate) fn comment_reads(&self) -> Vec<IssueNumber> {
        self.comment_reads.borrow().clone()
    }

    /// Make [`GitHub::issue_comments`] fail for `issue`.
    #[cfg(test)]
    pub(crate) fn fail_comments_of(&self, issue: Option<IssueNumber>) {
        self.failing_comments.set(issue);
    }

    /// The `updated_at` of the change counted `at`.
    fn updated_at(&self, at: u64) -> String {
        self.times
            .borrow()
            .iter()
            .find(|(n, _)| *n == at)
            .map_or_else(|| format!("{at:012}"), |(_, time)| time.clone())
    }

    /// Change the issue as someone on GitHub would: its title, body, labels
    /// or milestone.
    pub(crate) fn edit_issue(&self, issue: IssueNumber, edit: impl FnOnce(&mut Issue)) {
        if let Some(found) = self
            .issues
            .borrow_mut()
            .iter_mut()
            .find(|known| known.number == issue)
        {
            edit(found);
        }
        self.touch(issue);
    }

    /// The issue as GitHub shows it now.
    pub(crate) fn issue(&self, issue: IssueNumber) -> Option<Issue> {
        self.issues
            .borrow()
            .iter()
            .find(|known| known.number == issue)
            .cloned()
    }

    /// Every change yard wrote to an issue, oldest first.
    #[cfg(test)]
    pub(crate) fn issue_writes(&self) -> Vec<(IssueNumber, IssueWrite)> {
        self.issue_writes.borrow().clone()
    }

    /// Whether the milestone titled `title` is closed; `None` when the fake
    /// has none. Filing or writing an issue with a milestone makes it.
    pub fn milestone_closed(&self, title: &str) -> Option<bool> {
        self.milestones.borrow().get(title).copied()
    }

    /// Every milestone yard closed (`true`) or opened, oldest first.
    pub fn milestone_writes(&self) -> Vec<(String, bool)> {
        self.milestone_writes.borrow().clone()
    }

    /// An issue `open_issues` lists, in the order added; once set closed,
    /// `closed_issues` lists it instead.
    pub(crate) fn add_issue(&self, issue: Issue) {
        let number = issue.number;
        self.issues.borrow_mut().push(issue);
        self.touch(number);
    }

    /// A comment on `issue`, after those added before.
    #[cfg(test)]
    pub(crate) fn add_comment(&self, issue: IssueNumber, comment: IssueComment) {
        self.issue_comments.borrow_mut().push((issue, comment));
        self.touch(issue);
    }

    /// What `external_issue` answers for `name` (`owner/repo#n`); one never
    /// set cannot be read.
    pub fn set_external(&self, name: &str, found: ExternalIssue) {
        self.externals
            .borrow_mut()
            .retain(|(known, _)| known != name);
        self.externals.borrow_mut().push((name.to_string(), found));
    }

    /// Every `external_issue` call so far, as `(as_repo, name)`.
    pub fn external_reads(&self) -> Vec<(String, String)> {
        self.external_reads.borrow().clone()
    }

    /// The state `issue_state` reads for `issue`. An issue set closed leaves
    /// `open_issues`. An issue never added or set reads as closed.
    pub(crate) fn set_issue_state(&self, issue: IssueNumber, state: IssueState) {
        // Reopening undoes a close the fake was asked to make.
        if state == IssueState::Open {
            self.closed.borrow_mut().retain(|(n, _)| *n != issue);
        }
        self.issue_states.borrow_mut().retain(|(n, _)| *n != issue);
        self.issue_states.borrow_mut().push((issue, state));
        self.touch(issue);
    }

    fn polled(&self, repo: &str, issue: Issue, at: u64) -> Result<PolledIssue, PortError> {
        Ok(PolledIssue {
            state: self.issue_state(repo, issue.number)?,
            closed_by: self
                .closers
                .borrow()
                .iter()
                .rev()
                .find(|(n, _)| *n == issue.number)
                .map(|(_, login)| login.clone()),
            issue,
            updated_at: self.updated_at(at),
        })
    }

    /// `login` closes `issue` on GitHub.
    #[cfg(test)]
    pub(crate) fn close_by(&self, issue: IssueNumber, login: &str) {
        self.closers.borrow_mut().push((issue, login.to_string()));
        self.set_issue_state(issue, IssueState::Closed);
    }

    /// An open PR at `head` whose one check, `ci`, is in `state`, on the
    /// first attempt of Actions run 1.
    pub fn snapshot(head: &CommitSha, state: CheckState) -> PrSnapshot {
        FakeCodeHost::snapshot_at(head, state, 1)
    }

    /// [`FakeCodeHost::snapshot`] with `ci` on `attempt` of run 1.
    pub fn snapshot_at(head: &CommitSha, state: CheckState, attempt: u32) -> PrSnapshot {
        PrSnapshot {
            head: head.clone(),
            state: PrState::Open,
            checks: vec![Check {
                name: "ci".to_string(),
                state,
                // As the live adapter reads them: only a failed check has its
                // run (a pending one's comes from `pending_runs`).
                run: (state != CheckState::Pending).then_some(RunAttempt { run: 1, attempt }),
                queued: state == CheckState::Pending,
                platform: None,
                conclusion: state.conclusion(),
            }],
            mergeable: Mergeable::Mergeable,
            merge_commit: None,
            behind: false,
            draft: false,
        }
    }

    /// Make the next `rerun_failed` or `rerun_failed_jobs` answer `answer`
    /// and do nothing else; a `NotYet` is answered by the next
    /// `failed_runs` too, as [`FailedRuns::NotDone`].
    pub fn answer_next_rerun(&self, answer: Rerun) {
        self.next_rerun.replace(Some(answer));
    }

    /// A failed Actions run on `commit` that none of the PR's checks shows,
    /// on its first attempt: an older run a later one superseded, or one
    /// that failed after the PR was read. `finished` is whether it has
    /// completed; `rerun_failed` asks for nothing while it has not.
    pub fn add_failed_run(&self, commit: &CommitSha, run: i64, finished: bool) {
        let run = RunAttempt { run, attempt: 1 };
        self.extra_runs
            .borrow_mut()
            .push((commit.clone(), run, finished));
    }

    /// Set the PR's creation time for branch lookup tests.
    pub fn set_pr_created(&self, pr: PrNumber, at: Timestamp) {
        if let Some(created) = self.pr_created.borrow_mut().get_mut(pr.0 as usize - 1) {
            *created = Some(at);
        }
    }

    /// Replace what GitHub shows for `pr`.
    pub fn set_pr(&self, pr: PrNumber, snapshot: PrSnapshot) -> Result<(), PortError> {
        let index = self.index(pr)?;
        self.prs.borrow_mut()[index] = snapshot;
        Ok(())
    }

    /// Every PR opened so far, oldest first.
    pub fn opened(&self) -> Vec<OpenPr> {
        self.opened.borrow().clone()
    }

    /// Every body set on a PR after it opened, oldest first.
    pub fn bodies(&self) -> Vec<(PrNumber, String)> {
        self.bodies.borrow().clone()
    }

    /// Every title set on a PR after it opened, oldest first.
    pub fn titles(&self) -> Vec<(PrNumber, String)> {
        self.titles.borrow().clone()
    }

    /// The PR title and body writes and the base reads, in call order, as
    /// `"write"` and `"base"`.
    pub fn write_and_base_order(&self) -> Vec<&'static str> {
        self.order.borrow().clone()
    }

    /// The squash title and message of every merge that went through,
    /// oldest first.
    pub fn squashes(&self) -> Vec<(PrNumber, Squash)> {
        self.squashes.borrow().clone()
    }

    /// The PR's body as GitHub shows it now: the last one set, else the one
    /// it opened with.
    pub fn body(&self, pr: PrNumber) -> Option<String> {
        let set = self
            .bodies
            .borrow()
            .iter()
            .rev()
            .find(|(on, _)| *on == pr)
            .cloned();
        let opened = usize::try_from(pr.0 - 1).ok();
        let opened = opened.and_then(|index| self.opened.borrow().get(index).cloned());
        set.map(|(_, body)| body).or(opened.map(|open| open.body))
    }

    /// The issues the PR's body links for closing, as GitHub reads it: a
    /// closing keyword, an optional colon and spaces, then `#N` or
    /// `owner/repo#N` outside a code span.
    pub fn closing_references(&self, pr: PrNumber) -> Vec<IssueNumber> {
        const KEYWORDS: [&str; 9] = [
            "close", "closes", "closed", "fix", "fixes", "fixed", "resolve", "resolves", "resolved",
        ];
        let body = self.body(pr).unwrap_or_default();
        let mut found = Vec::new();
        for line in body.lines() {
            let words: Vec<&str> = line.split_whitespace().collect();
            for pair in words.windows(2) {
                let keyword = pair[0].trim_end_matches(':').to_ascii_lowercase();
                let keyword = keyword.trim_start_matches(|c: char| !c.is_ascii_alphabetic());
                if !KEYWORDS.contains(&keyword) {
                    continue;
                }
                if pair[1].starts_with('`') {
                    continue;
                }
                let reference = pair[1].trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
                let number = reference.rsplit_once('#').map(|(_, number)| number);
                if let Some(Ok(number)) = number.map(str::parse::<i64>) {
                    found.push(IssueNumber(number));
                }
            }
        }
        found
    }

    /// Every review status posted so far, oldest first.
    pub fn statuses(&self) -> Vec<(CommitSha, ReviewStatus)> {
        self.statuses.borrow().clone()
    }

    /// Every issue comment posted so far, oldest first.
    pub fn comments(&self) -> Vec<(IssueNumber, String)> {
        self.comments.borrow().clone()
    }

    /// The labels issue `issue` carries now, in the order put on.
    #[cfg(test)]
    pub(crate) fn labels(&self, issue: IssueNumber) -> Vec<String> {
        self.issues
            .borrow()
            .iter()
            .find(|known| known.number == issue)
            .map(|known| known.labels.clone())
            .unwrap_or_default()
    }

    /// The labels of `issue`, changed by `change`; a 404 for an issue never
    /// added.
    fn relabel(
        &self,
        issue: IssueNumber,
        change: impl FnOnce(&mut Vec<String>),
    ) -> Result<(), PortError> {
        let mut issues = self.issues.borrow_mut();
        let known = issues
            .iter_mut()
            .find(|known| known.number == issue)
            .ok_or_else(|| failed(format!("#{issue}: GitHub answered 404")))?;
        change(&mut known.labels);
        Ok(())
    }

    /// Make each `remove_label` fail, or stop failing.
    #[cfg(test)]
    pub(crate) fn fail_remove_label(&self, fail: bool) {
        self.fail_remove_label.set(fail);
    }

    /// Every issue closed, oldest first. Closing a closed issue adds nothing.
    pub fn closed_issues(&self) -> Vec<(IssueNumber, IssueClose)> {
        self.closed.borrow().clone()
    }

    /// Every PR comment posted by `close_pr`, oldest first.
    pub fn pr_comments(&self) -> Vec<(PrNumber, String)> {
        self.pr_comments.borrow().clone()
    }

    /// Make the next `merge` merge and then fail, as a pass that died after
    /// GitHub merged and before it could record the merge.
    pub fn die_after_next_merge(&self) {
        self.die_after_merge.set(true);
    }

    /// Refuse every merge from now on, while `refuse` holds, as GitHub
    /// refuses the App's merge of a PR that changes a workflow file (t-909).
    pub fn refuse_workflow_merges(&self, refuse: bool) {
        self.refuse_workflow.set(refuse);
    }

    /// Make the next `merge` time out with no answer, leaving the PR
    /// `state`: merged (GitHub took it), open (it never arrived) or closed
    /// (closed by hand meanwhile). The `failed_reads` PR reads after it
    /// fail, as [`FakeCodeHost::fail_next_reads`].
    pub fn time_out_next_merge(&self, state: PrState, failed_reads: u32) {
        self.merge_times_out.set(Some((state, failed_reads)));
    }

    /// Run `act` before every PR read from now on.
    pub fn on_read(&self, act: impl FnMut() + Send + 'static) {
        *self.on_read.borrow_mut() = Some(Box::new(act));
    }

    /// Make the next `reads` PR reads fail, as GitHub not answering does;
    /// `u32::MAX` for every one.
    pub fn fail_next_reads(&self, reads: u32) {
        self.read_failures.set(reads);
    }

    /// Make each PR read take `each` on `clock`, which moves on by it. A
    /// bounded read (`fetch_pr_within`) that would take longer than its
    /// limit takes the limit and then times out.
    pub fn reads_take(
        &self,
        clock: std::sync::Arc<dyn crate::ports::clock::Clock>,
        each: std::time::Duration,
    ) {
        *self.read_clock.borrow_mut() = Some(clock);
        self.read_cost.set(each);
    }

    /// The limit of each bounded PR read so far, oldest first.
    pub fn read_limits(&self) -> Vec<std::time::Duration> {
        self.read_limits.borrow().clone()
    }

    /// Every call so far that looks up or reads a PR, or asks for main's
    /// head, checks or finished runs, by method name.
    pub fn brief_reads(&self) -> Vec<&'static str> {
        self.brief_reads.borrow().clone()
    }

    /// How many PR reads were asked so far, answered or not.
    pub fn pr_reads(&self) -> u32 {
        self.pr_reads.get()
    }

    /// Make the next `rerun_failed` ask for the rerun and then fail, as a
    /// pass that died after GitHub accepted it and before it was recorded.
    pub fn die_after_next_rerun(&self) {
        self.die_after_rerun.set(true);
    }

    /// Make `rerun_failed_jobs` refuse `run` with `reason` whenever it
    /// would send it, until [`FakeCodeHost::accept_reruns`].
    pub fn refuse_rerun_of(&self, run: i64, reason: &str) {
        self.refused_run.replace(Some((run, reason.to_string())));
    }

    /// Stop refusing the run [`FakeCodeHost::refuse_rerun_of`] named.
    pub fn accept_reruns(&self) {
        self.refused_run.replace(None);
    }

    /// Make the next `rerun_failed_jobs` fail having asked for nothing, as
    /// a pass that died after recording its ask and before sending it.
    pub fn fail_before_next_rerun(&self) {
        self.fail_before_rerun.set(true);
    }

    /// Make the next `create_issue` file the issue and then fail, as a pass
    /// that died after GitHub accepted it and before it recorded the number.
    #[cfg(test)]
    pub(crate) fn die_after_next_create_issue(&self) {
        self.die_after_create.set(true);
    }

    /// Make `tokens` the credentials this adapter holds, as a live one holds
    /// installation tokens.
    #[cfg(test)]
    pub(crate) fn hold_tokens(&self, tokens: &[&str]) {
        *self.held.borrow_mut() = tokens.iter().map(|token| token.to_string()).collect();
    }

    /// Make the next `close_issue` fail, as a crash partway would.
    /// Make the next `close_pr` find the PR merged: a merge that won the race
    /// against the close.
    pub fn merge_during_next_close(&self) {
        self.merge_on_close.set(true);
    }

    /// Make the next `set_pr_body` fail, as a rate limit would.
    pub fn fail_next_set_pr_body(&self) {
        self.fail_body.set(true);
    }

    /// Run `act` as the next `open_pr` begins: something that happens
    /// between a caller building the PR's request and GitHub opening it.
    #[cfg(test)]
    pub(crate) fn before_next_open(&self, act: impl FnOnce() + Send + 'static) {
        self.before_open.replace(Some(Box::new(act)));
    }

    /// Run `act` as the next `merge` call begins and hold it there until
    /// `act` returns: a merge call that is slow, with the caller inside it.
    pub fn before_next_merge(&self, act: impl FnOnce() + Send + 'static) {
        self.before_merge.replace(Some(Box::new(act)));
    }

    /// [`FakeCodeHost::before_next_merge`] for a merge call that holds a lock:
    /// after `act` the call waits until the lock's keeper has given up on the
    /// lock, as a real request takes the time the keeper needs, then answers
    /// that the lock was lost.
    pub fn lose_lock_in_next_merge(&self, act: impl FnOnce() + Send + 'static) {
        self.before_next_merge(act);
        self.await_loss.set(true);
    }

    /// The next `upsert_comment` call fails.
    pub fn fail_next_upsert_comment(&self) {
        self.fail_upsert.set(true);
    }

    pub fn fail_next_close_issue(&self) {
        self.fail_close.set(true);
    }

    /// The test names the failed jobs' logs give for `commit`.
    pub fn set_failed_tests(&self, commit: &CommitSha, tests: &[&str]) {
        let tests = tests.iter().map(|name| name.to_string()).collect();
        self.failed_tests.borrow_mut().push((commit.clone(), tests));
    }

    /// A failed job on `commit`, for [`GitHub::job_failures`].
    pub fn add_job_failure(&self, commit: &CommitSha, job: &str, names: &[&str], cancelled: bool) {
        let failure = JobFailure {
            job: job.to_string(),
            names: names.iter().map(|name| name.to_string()).collect(),
            cancelled,
        };
        self.job_failures
            .borrow_mut()
            .push((commit.clone(), failure));
    }

    /// A failed job's log on `commit`, for [`GitHub::failed_logs`].
    pub fn add_failed_log(&self, commit: &CommitSha, job: &str, log: &str) {
        self.add_failed_log_in(commit, "", 0, job, log);
    }

    /// [`Self::add_failed_log`] for a job of `workflow`'s run `run`.
    pub fn add_failed_log_in(
        &self,
        commit: &CommitSha,
        workflow: &str,
        run: i64,
        job: &str,
        log: &str,
    ) {
        let log = FailedLog {
            run,
            workflow: workflow.to_string(),
            job: job.to_string(),
            log: log.to_string(),
            run_unfinished: false,
        };
        self.failed_logs.borrow_mut().push((commit.clone(), log));
    }

    /// A finished failed job's log in `workflow`'s run `run`, which is
    /// still going until [`Self::end_run`].
    pub fn add_unfinished_log(
        &self,
        commit: &CommitSha,
        workflow: &str,
        run: i64,
        job: &str,
        log: &str,
    ) {
        self.set_run_going(commit, run);
        self.add_failed_log_in(commit, workflow, run, job, log);
        if let Some((_, added)) = self.failed_logs.borrow_mut().last_mut() {
            added.run_unfinished = true;
        }
    }

    /// Run `run` on `commit` is still going until [`Self::end_run`].
    pub fn set_run_going(&self, commit: &CommitSha, run: i64) {
        self.going_runs.borrow_mut().push((commit.clone(), run));
    }

    /// GitHub now gives `job`'s log on `commit` as `text`.
    pub fn set_failed_log(&self, commit: &CommitSha, job: &str, text: &str) {
        for (on, log) in self.failed_logs.borrow_mut().iter_mut() {
            if on == commit && log.job == job {
                log.log = text.to_string();
            }
        }
    }

    /// Run `run` on `commit` has ended: its logs are a finished run's.
    pub fn end_run(&self, commit: &CommitSha, run: i64) {
        self.going_runs
            .borrow_mut()
            .retain(|(on, going)| on != commit || *going != run);
        for (on, log) in self.failed_logs.borrow_mut().iter_mut() {
            if on == commit && log.run == run {
                log.run_unfinished = false;
            }
        }
    }

    /// Every commit whose failed jobs were rerun, oldest first.
    pub fn reruns(&self) -> Vec<CommitSha> {
        self.reruns.borrow().clone()
    }

    /// PRs opened from now on start with their `ci` check in `state`.
    pub fn open_with(&self, state: CheckState) {
        self.opens_with.set(state);
    }

    /// Set what [`GitHub::base_ci`] answers. Green at first.
    pub fn set_base(&self, ci: BaseCi) {
        // A test changing main stands for a reading that has since aged.
        self.main_state.forget_all();
        self.base.set(ci);
    }

    /// Make the next `base_head` calls answer `heads`, one each.
    pub fn queue_base_heads(&self, heads: &[&str]) {
        *self.base_heads.borrow_mut() = heads
            .iter()
            .map(|head| Some(CommitSha(head.to_string())))
            .collect();
    }

    /// Make main red at `head`, with the checks named failed on it, each on
    /// Actions run 9. [`FakeCodeHost::set_base`] turns it green again.
    pub fn set_main_red(&self, head: &str, failed: &[&str]) {
        self.set_main_red_attempt(head, failed, 1);
    }

    /// [`FakeCodeHost::set_main_red`] on attempt `attempt` of run 9.
    pub(crate) fn set_main_red_attempt(&self, head: &str, failed: &[&str], attempt: u32) {
        // A test changing main stands for a reading that has since aged.
        self.main_state.forget_all();
        self.base.set(BaseCi::Red);
        let failed = failed.iter().map(|name| Check {
            name: name.to_string(),
            state: CheckState::Failed,
            run: Some(RunAttempt { run: 9, attempt }),
            queued: false,
            platform: None,
            conclusion: CheckState::Failed.conclusion(),
        });
        *self.base_failed.borrow_mut() = (Some(CommitSha(head.to_string())), failed.collect());
    }

    /// Make main's last finished push run, run 9 at `commit`, one that
    /// failed the checks named: none for a run that passed.
    pub fn set_finished_main(&self, commit: &str, failed: &[&str]) {
        let failed = failed.iter().map(|name| Check {
            name: name.to_string(),
            state: CheckState::Failed,
            run: Some(RunAttempt { run: 9, attempt: 1 }),
            queued: false,
            platform: None,
            conclusion: CheckState::Failed.conclusion(),
        });
        *self.last_finished.borrow_mut() = Some(vec![FinishedMainRun {
            commit: CommitSha(commit.to_string()),
            run: Some(9),
            failed: failed.collect(),
        }]);
    }

    /// Make `name` a required check, as the ruleset's list does: `merge`
    /// refuses a PR where it is absent or not passing. None are required at
    /// first.
    pub fn require_check(&self, name: &str) {
        self.required.borrow_mut().push(name.to_string());
    }

    fn index(&self, pr: PrNumber) -> Result<usize, PortError> {
        usize::try_from(pr.0 - 1)
            .ok()
            .filter(|index| *index < self.prs.borrow().len())
            .ok_or_else(|| failed(format!("no pull request #{pr}")))
    }
}

impl FakeCodeHost {
    /// Make `repo` allow auto-merge, or not.
    pub fn set_allows_auto_merge(&self, repo: &str, allows: bool) {
        let mut repos = self.auto_merge.borrow_mut();
        repos.retain(|allowed| allowed != repo);
        if allows {
            repos.push(repo.to_string());
        }
    }
}

impl FakeCodeHost {
    /// Main's commits, newest first, each with its CI. A commit not listed
    /// reads [`super::CommitCi::Missing`].
    pub fn set_history(&self, history: Vec<(CommitSha, super::CommitCi)>) {
        *self.history.borrow_mut() = history;
    }

    /// Make main's history `history` once the next [`GitHub::base_commits`]
    /// read has answered: main that moves between two reads of one pass.
    pub fn set_history_after_next_read(&self, history: Vec<(CommitSha, super::CommitCi)>) {
        *self.history_next.borrow_mut() = Some(history);
    }

    /// Run `change` once the `nth` [`GitHub::base_commits`] read from now
    /// (1 is the next) has answered: runs or artifacts that change between
    /// two reads of one pass, such as a rerun of main's run on the same
    /// commit.
    pub fn after_history_read(
        &self,
        nth: u32,
        change: impl FnOnce(&FakeCodeHost) + Send + 'static,
    ) {
        *self.on_history_read.borrow_mut() = Some((nth, Box::new(change)));
    }

    /// Make [`GitHub::commit_check_passed`] deny `name` on `commit`; every
    /// other check has passed.
    pub fn set_check_unpassed(&self, commit: &str, name: &str) {
        let unpassed = (commit.to_string(), name.to_string());
        self.check_unpassed.borrow_mut().push(unpassed);
    }

    /// The checks [`GitHub::commit_failed`] answers for `commit`, each
    /// failed on Actions run 9.
    pub fn set_commit_failed(&self, commit: &str, failed: &[&str]) {
        let failed = failed
            .iter()
            .map(|name| Check {
                name: name.to_string(),
                state: CheckState::Failed,
                run: Some(RunAttempt { run: 9, attempt: 1 }),
                queued: false,
                platform: None,
                conclusion: CheckState::Failed.conclusion(),
            })
            .collect();
        self.commit_failed
            .borrow_mut()
            .push((CommitSha(commit.to_string()), failed));
    }
}

impl Default for FakeCodeHost {
    fn default() -> FakeCodeHost {
        FakeCodeHost::new()
    }
}

impl GitHub for FakeCodeHost {
    fn main_state_cache(&self) -> Option<(&super::main_state_cache::MainStateCache, &str)> {
        // The fake holds one base per repo, so any one key will do.
        Some((&self.main_state, "the fake's base"))
    }
    fn main_run_cache(&self) -> Option<&super::main_run_cache::MainRunCache> {
        Some(&self.main_verdict_runs)
    }
    fn open_pr(&self, request: &OpenPr) -> Result<PrNumber, PortError> {
        if let Some(act) = self.before_open.take() {
            act();
        }
        let mut opened = self.opened.borrow_mut();
        let mut prs = self.prs.borrow_mut();
        // `opened` and `prs` run in step: entry n is pull request n + 1.
        let open = opened.iter().zip(prs.iter()).position(|(earlier, pr)| {
            earlier.repo == request.repo
                && earlier.branch == request.branch
                && pr.state == PrState::Open
        });
        let number = open.map_or(prs.len() + 1, |index| index + 1);
        let pr = i64::try_from(number)
            .map(PrNumber)
            .map_err(|error| failed(error.to_string()))?;
        if open.is_none() {
            opened.push(request.clone());
            prs.push(FakeCodeHost::snapshot(&request.head, self.opens_with.get()));
            self.pr_created.borrow_mut().push(None);
        } else {
            self.bodies.borrow_mut().push((pr, request.body.clone()));
            self.titles.borrow_mut().push((pr, request.title.clone()));
        }
        Ok(pr)
    }

    fn find_pr(
        &self,
        repo: &str,
        branch: &str,
        created_since: Option<Timestamp>,
    ) -> Result<Option<PrNumber>, PortError> {
        self.brief_reads.borrow_mut().push("find_pr");
        let opened = self.opened.borrow();
        let prs = self.prs.borrow();
        let created = self.pr_created.borrow();
        let theirs: Vec<usize> = opened
            .iter()
            .enumerate()
            .filter(|(index, earlier)| {
                earlier.repo == repo
                    && earlier.branch == branch
                    && created_since.is_none_or(|since| {
                        created[*index].is_none_or(|at| at.0 >= since.0.div_euclid(1_000) * 1_000)
                    })
            })
            .map(|(index, _)| index)
            .collect();
        let open = theirs
            .iter()
            .find(|index| prs[**index].state == PrState::Open);
        let found = open.or(theirs.last()).copied();
        Ok(found.map(|index| PrNumber(index as i64 + 1)))
    }

    fn fetch_pr_within(
        &self,
        repo: &str,
        pr: PrNumber,
        within: std::time::Duration,
    ) -> Result<PrSnapshot, PortError> {
        self.read_limits.borrow_mut().push(within);
        let cost = self.read_cost.get();
        if cost > within {
            self.pr_reads.set(self.pr_reads.get() + 1);
            if let Some(act) = self.on_read.borrow_mut().as_mut() {
                act();
            }
            if let Some(clock) = self.read_clock.borrow().as_ref() {
                clock.sleep(within);
            }
            return Err(failed(format!("reading #{pr} timed out")));
        }
        self.fetch_pr(repo, pr)
    }

    fn fetch_pr(&self, _repo: &str, pr: PrNumber) -> Result<PrSnapshot, PortError> {
        self.brief_reads.borrow_mut().push("fetch_pr");
        self.pr_reads.set(self.pr_reads.get() + 1);
        if let Some(act) = self.on_read.borrow_mut().as_mut() {
            act();
        }
        if let Some(clock) = self.read_clock.borrow().as_ref() {
            clock.sleep(self.read_cost.get());
        }
        let failures = self.read_failures.get();
        if failures > 0 {
            if failures != u32::MAX {
                self.read_failures.set(failures - 1);
            }
            return Err(failed(format!("reading #{pr} timed out")));
        }
        let mut snapshot = self.prs.borrow()[self.index(pr)?].clone();
        snapshot.draft = self.is_draft(pr);
        Ok(snapshot)
    }

    fn pr_body(&self, _repo: &str, pr: PrNumber) -> Result<Option<String>, PortError> {
        Ok(self.body(pr))
    }

    fn set_pr_body(&self, _repo: &str, pr: PrNumber, body: &str) -> Result<(), PortError> {
        self.index(pr)?;
        if self.fail_body.replace(false) {
            return Err(failed("rate limited".to_string()));
        }
        self.order.borrow_mut().push("write");
        self.bodies.borrow_mut().push((pr, body.to_string()));
        Ok(())
    }

    fn set_pr_title(&self, _repo: &str, pr: PrNumber, title: &str) -> Result<(), PortError> {
        self.index(pr)?;
        self.order.borrow_mut().push("write");
        self.titles.borrow_mut().push((pr, title.to_string()));
        Ok(())
    }

    fn mark_ready(&self, _repo: &str, pr: PrNumber) -> Result<(), PortError> {
        self.index(pr)?;
        match self.ready_failures.borrow_mut().pop_front() {
            Some(ReadyFailure::Transient) => {
                return Err(PortError::RateLimited {
                    port: "github",
                    wait: std::time::Duration::from_secs(60),
                    message: format!("mark #{pr} ready: GitHub answered 502: Bad Gateway"),
                    held_by: crate::ports::HeldBy::Port,
                });
            }
            Some(ReadyFailure::Refused) => {
                return Err(failed(format!(
                    "mark #{pr} ready: GitHub answered 403: Resource not accessible by integration"
                )));
            }
            None => {}
        }
        if self.is_draft(pr) {
            self.marked_ready.borrow_mut().push(pr);
        }
        Ok(())
    }

    fn post_status(
        &self,
        _repo: &str,
        commit: &CommitSha,
        status: ReviewStatus,
    ) -> Result<(), PortError> {
        self.statuses.borrow_mut().push((commit.clone(), status));
        Ok(())
    }

    /// The hook of [`FakeCodeHost::before_next_merge`] runs first, as time
    /// passes inside a real call, and the flag is read after it.
    fn merge_unless_lost(
        &self,
        repo: &str,
        pr: PrNumber,
        head: &CommitSha,
        squash: &Squash,
        lost: &std::sync::Arc<crate::types::LockWatch>,
    ) -> Result<CommitSha, PortError> {
        if let Some(act) = self.before_merge.take() {
            act();
            if self.await_loss.take() {
                // The keeper's thread is not ours to step: wait on its flag.
                let start = std::time::Instant::now();
                while !lost.lost() {
                    assert!(
                        start.elapsed() < std::time::Duration::from_secs(10),
                        "the merge lock's keeper never gave up the lock"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
        }
        if lost.lost() {
            return Err(PortError::LockLost { port: "github" });
        }
        self.merge(repo, pr, head, squash)
    }

    fn merge(
        &self,
        repo: &str,
        pr: PrNumber,
        head: &CommitSha,
        squash: &Squash,
    ) -> Result<CommitSha, PortError> {
        let _moved = self.main_state.forget_after(repo);
        if let Some(act) = self.before_merge.take() {
            act();
        }
        let index = self.index(pr)?;
        let mut prs = self.prs.borrow_mut();
        let snapshot = &mut prs[index];
        let unanswered = |message: String| PortError::Unknown {
            port: "github",
            message,
        };
        let timed_out = || unanswered(format!("merging #{pr} timed out after 30s"));
        match self.merge_times_out.get() {
            Some((PrState::Open, reads)) => {
                self.merge_times_out.set(None);
                self.read_failures.set(reads);
                return Err(timed_out());
            }
            Some((PrState::Closed, reads)) => {
                self.merge_times_out.set(None);
                self.read_failures.set(reads);
                snapshot.state = PrState::Closed;
                return Err(timed_out());
            }
            _ => {}
        }
        let approved = self
            .statuses
            .borrow()
            .iter()
            .any(|(commit, _)| commit == head);
        let green = self.required.borrow().iter().all(|name| {
            snapshot
                .checks
                .iter()
                .any(|check| check.name == *name && check.state == CheckState::Passed)
        });
        if snapshot.state == PrState::Open && snapshot.head != *head {
            return Err(PortError::HeadMoved {
                port: "github",
                message: format!("#{pr} is at {}, not {head}", snapshot.head),
            });
        }
        if snapshot.state != PrState::Open || !green || !approved || snapshot.conflicting() {
            return Err(PortError::NotMergeable {
                port: "github",
                message: format!(
                    "#{pr} at {head} needs to be open, with its required checks passing, an \
                     approved review status and no conflict with its base"
                ),
            });
        }
        if self.refuse_workflow.get() {
            return Err(PortError::WorkflowRefused {
                port: "github",
                message: format!(
                    "#{pr} at {head}: refusing to allow a GitHub App to create or update \
                     workflow `.github/workflows/ci.yml` without `workflows` permission"
                ),
            });
        }
        let commit = CommitSha(format!("merge-{head}"));
        snapshot.state = PrState::Merged;
        snapshot.merge_commit = Some(commit.clone());
        self.squashes.borrow_mut().push((pr, squash.clone()));
        if self.die_after_merge.replace(false) {
            return Err(unanswered(format!("the pass died after merging #{pr}")));
        }
        if let Some((_, reads)) = self.merge_times_out.take() {
            self.read_failures.set(reads);
            return Err(timed_out());
        }
        Ok(commit)
    }

    fn post_resolution(
        &self,
        _repo: &str,
        issue: IssueNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        let mut comments = self.comments.borrow_mut();
        let posted = comments
            .iter()
            .any(|(on, text)| *on == issue && text.lines().next() == Some(marker));
        if !posted {
            comments.push((issue, format!("{marker}\n\n{body}")));
        }
        Ok(())
    }

    fn close_issue(
        &self,
        _repo: &str,
        issue: IssueNumber,
        how: IssueClose,
    ) -> Result<(), PortError> {
        if self.fail_close.replace(false) {
            return Err(failed(format!("closing #{issue} failed")));
        }
        let mut closed = self.closed.borrow_mut();
        if !closed.iter().any(|(on, _)| *on == issue) {
            closed.push((issue, how));
        }
        drop(closed);
        if self.issue(issue).is_some() {
            self.touch(issue);
        }
        Ok(())
    }

    fn close_pr(
        &self,
        _repo: &str,
        pr: PrNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        let index = self.index(pr)?;
        let mut comments = self.pr_comments.borrow_mut();
        let posted = comments
            .iter()
            .any(|(on, text)| *on == pr && text.lines().next() == Some(marker));
        if !posted {
            comments.push((pr, format!("{marker}\n\n{body}")));
        }
        // A merged PR stays merged; closing an open one closes it.
        let snapshot = &mut self.prs.borrow_mut()[index];
        if snapshot.state == PrState::Open {
            snapshot.state = match self.merge_on_close.replace(false) {
                true => {
                    snapshot.merge_commit = Some(CommitSha(format!("merge-{}", snapshot.head)));
                    PrState::Merged
                }
                false => PrState::Closed,
            };
        }
        Ok(())
    }

    /// Reruns once per commit, as the live port does: the failed checks on
    /// PRs at `commit` still on their run's first attempt go back to pending
    /// on its next. Every call reports the runs rerun on `commit`.
    fn rerun_failed(&self, repo: &str, commit: &CommitSha) -> Result<Rerun, PortError> {
        let _moved = self.main_state.forget_after(repo);
        if let Some(answer) = self.next_rerun.take() {
            return Ok(answer);
        }
        let mut runs = Vec::new();
        let mut rerun = false;
        let first = !self.reruns.borrow().contains(commit);
        if self
            .extra_runs
            .borrow()
            .iter()
            .any(|(on, _, finished)| on == commit && !finished)
        {
            return Ok(Rerun::NotYet);
        }
        for (on, run, _) in self.extra_runs.borrow_mut().iter_mut() {
            if first && on == commit && run.attempt == 1 {
                run.attempt += 1;
                rerun = true;
            }
            if on == commit && run.attempt > 1 {
                runs.push(*run);
            }
        }
        for pr in self.prs.borrow_mut().iter_mut() {
            if pr.head != *commit {
                continue;
            }
            for check in pr.checks.iter_mut() {
                let Some(run) = check.run.as_mut() else {
                    continue;
                };
                if first && check.state == CheckState::Failed && run.attempt == 1 {
                    check.state = CheckState::Pending;
                    run.attempt += 1;
                    rerun = true;
                }
                if run.attempt > 1 && !runs.contains(run) {
                    runs.push(*run);
                }
            }
        }
        if rerun {
            self.reruns.borrow_mut().push(commit.clone());
        }
        if self.die_after_rerun.replace(false) {
            return Err(failed(format!("the pass died after rerunning {commit}")));
        }
        let tests = self.failed_tests.borrow();
        let found = tests.iter().find(|(on, _)| on == commit);
        let tests = found.map(|(_, tests)| tests.clone()).unwrap_or_default();
        Ok(Rerun::Requested { runs, tests })
    }

    /// The runs of the failed checks on PRs at `commit` and its added
    /// failed runs, each at its attempt; `NotDone` while an added run has
    /// not completed. Changes nothing.
    fn failed_runs(&self, _repo: &str, commit: &CommitSha) -> Result<FailedRuns, PortError> {
        if matches!(*self.next_rerun.borrow(), Some(Rerun::NotYet)) {
            self.next_rerun.take();
            return Ok(FailedRuns::NotDone);
        }
        let extra = self.extra_runs.borrow();
        let on = extra.iter().filter(|(on, _, _)| on == commit);
        if on.clone().any(|(_, _, finished)| !finished) {
            return Ok(FailedRuns::NotDone);
        }
        let mut runs: Vec<RunAttempt> = on.map(|(_, run, _)| *run).collect();
        for pr in self.prs.borrow().iter().filter(|pr| pr.head == *commit) {
            for check in pr.checks.iter().filter(|c| c.state == CheckState::Failed) {
                let Some(run) = check.run else {
                    continue;
                };
                if !runs.contains(&run) {
                    runs.push(run);
                }
            }
        }
        Ok(FailedRuns::Done(runs))
    }

    /// Reruns each of `runs` at its attempt, as often as asked: its failed
    /// checks on PRs at `commit` go back to pending on its next attempt.
    /// `commit` is listed in [`FakeCodeHost::reruns`] once per call.
    fn rerun_failed_jobs(
        &self,
        repo: &str,
        commit: &CommitSha,
        runs: &[RunAttempt],
    ) -> Result<Rerun, PortError> {
        let _moved = self.main_state.forget_after(repo);
        // A run past the attempt asked of took a rerun already: it is
        // reported at its attempt, as the live port does, and not rerun.
        let asked = |run: &RunAttempt| {
            runs.iter()
                .any(|r| r.run == run.run && run.attempt <= r.attempt)
        };
        // Only a request that would be sent meets a scripted answer or
        // death: a run already past its attempt sends nothing.
        let sends = self
            .extra_runs
            .borrow()
            .iter()
            .any(|(on, run, _)| on == commit && asked(run))
            || self.prs.borrow().iter().any(|pr| {
                pr.head == *commit
                    && pr.checks.iter().any(|check| {
                        check.state == CheckState::Failed && check.run.as_ref().is_none_or(asked)
                    })
            });
        if sends {
            let refused = self.refused_run.borrow().clone();
            if let Some((run, reason)) = refused
                && runs.iter().any(|r| r.run == run)
            {
                return Ok(Rerun::Refused(reason));
            }
            if let Some(answer) = self.next_rerun.take() {
                return Ok(answer);
            }
            if self.fail_before_rerun.replace(false) {
                return Err(failed(format!("the pass died before rerunning {commit}")));
            }
        }
        let mut now: Vec<RunAttempt> = Vec::new();
        for (on, run, _) in self.extra_runs.borrow_mut().iter_mut() {
            if on == commit && runs.iter().any(|r| r.run == run.run) {
                if asked(run) {
                    run.attempt += 1;
                }
                now.push(*run);
            }
        }
        for pr in self.prs.borrow_mut().iter_mut() {
            if pr.head != *commit {
                continue;
            }
            for check in pr.checks.iter_mut() {
                let Some(run) = check.run.as_mut() else {
                    if check.state == CheckState::Failed && runs.iter().any(|r| r.run == 1) {
                        check.run = Some(RunAttempt { run: 1, attempt: 2 });
                        check.state = CheckState::Pending;
                        now.push(RunAttempt { run: 1, attempt: 2 });
                    }
                    continue;
                };
                if check.state == CheckState::Failed && asked(run) {
                    check.state = CheckState::Pending;
                    run.attempt += 1;
                }
                if runs.iter().any(|r| r.run == run.run) && !now.contains(run) {
                    now.push(*run);
                }
            }
        }
        let runs = now;
        if sends {
            self.reruns.borrow_mut().push(commit.clone());
            if self.die_after_rerun.replace(false) {
                return Err(failed(format!("the pass died after rerunning {commit}")));
            }
        }
        let tests = self.failed_tests.borrow();
        let found = tests.iter().find(|(on, _)| on == commit);
        let tests = found.map(|(_, tests)| tests.clone()).unwrap_or_default();
        Ok(Rerun::Requested { runs, tests })
    }

    /// The runs on `commit` past their first attempt, and the failed tests
    /// set for it. Changes nothing.
    fn past_reruns(&self, _repo: &str, commit: &CommitSha) -> Result<Reruns, PortError> {
        let mut runs = Vec::new();
        for pr in self.prs.borrow().iter().filter(|pr| pr.head == *commit) {
            for run in pr.checks.iter().filter_map(|check| check.run.as_ref()) {
                if run.attempt > 1 && !runs.contains(run) {
                    runs.push(*run);
                }
            }
        }
        for (on, run, _) in self.extra_runs.borrow().iter() {
            if on == commit && run.attempt > 1 {
                runs.push(*run);
            }
        }
        let tests = self.failed_tests.borrow();
        let found = tests.iter().find(|(on, _)| on == commit);
        let tests = found.map(|(_, tests)| tests.clone()).unwrap_or_default();
        Ok(Reruns { runs, tests })
    }

    fn job_failures(&self, _repo: &str, commit: &CommitSha) -> Result<Vec<JobFailure>, PortError> {
        let failures = self.job_failures.borrow();
        let on = failures.iter().filter(|(on, _)| on == commit);
        Ok(on.map(|(_, failure)| failure.clone()).collect())
    }

    /// The logs added for `commit`.
    fn failed_logs(&self, _repo: &str, commit: &CommitSha) -> Result<Vec<FailedLog>, PortError> {
        if self.fail_log_reads.get() > 0 {
            self.fail_log_reads.set(self.fail_log_reads.get() - 1);
            return Err(failed("GitHub did not answer".to_string()));
        }
        let logs = self.failed_logs.borrow();
        let on = logs.iter().filter(|(on, _)| on == commit);
        Ok(on.map(|(_, log)| log.clone()).collect())
    }

    fn ended_runs(
        &self,
        _repo: &str,
        commit: &CommitSha,
        runs: &[RunAttempt],
    ) -> Result<Vec<RunAttempt>, PortError> {
        let going = self.going_runs.borrow();
        let ended = |run: &RunAttempt| !going.contains(&(commit.clone(), run.run));
        Ok(runs.iter().copied().filter(ended).collect())
    }

    fn ended_failed_logs(
        &self,
        repo: &str,
        commit: &CommitSha,
    ) -> Result<Vec<FailedLog>, PortError> {
        let mut logs = self.failed_logs(repo, commit)?;
        logs.retain(|log| !log.run_unfinished);
        Ok(logs)
    }

    fn finished_run_logs(
        &self,
        repo: &str,
        commit: &CommitSha,
        run: i64,
        _attempt: u32,
    ) -> Result<Vec<FailedLog>, PortError> {
        let mut logs = self.ended_failed_logs(repo, commit)?;
        logs.retain(|log| log.run == run);
        Ok(logs)
    }

    fn workflow_runs(
        &self,
        _repo: &str,
        workflow: &str,
        branch: &str,
    ) -> Result<Vec<WorkflowRun>, PortError> {
        self.workflow_reads.set(self.workflow_reads.get() + 1);
        if self.fail_workflow_reads.get() {
            return Err(failed("GitHub did not answer".to_string()));
        }
        let mut runs: Vec<WorkflowRun> = self
            .workflow_runs
            .borrow()
            .iter()
            .filter(|(named, run)| named == workflow && run.branch == branch)
            .map(|(_, run)| run.clone())
            .collect();
        runs.sort_by_key(|run| std::cmp::Reverse((run.created_at, run.id)));
        runs.truncate(super::WORKFLOW_RUNS);
        Ok(runs)
    }

    fn releases(&self, _repo: &str) -> Result<Vec<super::Release>, PortError> {
        if self.fail_workflow_reads.get() {
            return Err(failed("GitHub did not answer".to_string()));
        }
        let releases = self.releases.borrow();
        Ok(releases
            .iter()
            .map(|(release, _)| release.clone())
            .collect())
    }

    fn commit_contains(&self, _repo: &str, head: &str, commit: &str) -> Result<bool, PortError> {
        if self.fail_workflow_reads.get() {
            return Err(failed("GitHub did not answer".to_string()));
        }
        let releases = self.releases.borrow();
        Ok(releases
            .iter()
            .any(|(release, commits)| release.sha == head && commits.iter().any(|c| c == commit)))
    }

    fn workflow_run(&self, _repo: &str, id: i64) -> Result<Option<WorkflowRun>, PortError> {
        if self.fail_workflow_reads.get() {
            return Err(failed("GitHub did not answer".to_string()));
        }
        let runs = self.workflow_runs.borrow();
        Ok(runs
            .iter()
            .find(|(_, run)| run.id == id)
            .map(|(_, run)| run.clone()))
    }

    fn active_runs(&self, _repo: &str) -> Result<Vec<ActiveRun>, PortError> {
        Ok(self.fix_runs.borrow().0.clone())
    }

    fn cancel_run(&self, _repo: &str, run: RunAttempt) -> Result<RunAttempt, PortError> {
        if let Some(hook) = self.before_cancel.borrow().as_ref() {
            hook();
        }
        if self.fail_cancel.get() {
            return Err(super::cancel_refused("GitHub answered 422"));
        }
        let mut fix_runs = self.fix_runs.borrow_mut();
        // The run's current attempt, which a rerun since the listing moved.
        let mut current = fix_runs
            .0
            .iter()
            .find(|active| active.run.run == run.run)
            .map_or(run, |active| active.run);
        if let Some(attempt) = self.cancels_attempt.get() {
            current.attempt = attempt;
        }
        fix_runs.0.retain(|active| active.run.run != run.run);
        fix_runs.1.push(("cancel", current));
        if self.lose_cancel_answer.replace(false) {
            return Err(failed("GitHub did not answer".to_string()));
        }
        Ok(current)
    }

    fn rerun_run(&self, repo: &str, run: RunAttempt) -> Result<(), PortError> {
        let _moved = self.main_state.forget_after(repo);
        self.fix_runs.borrow_mut().1.push(("rerun", run));
        if self.lose_rerun_answer.replace(false) {
            for (_, current) in self.commit_runs.borrow_mut().iter_mut() {
                if current.run.run == run.run {
                    current.run.attempt += 1;
                    current.status = "in_progress".into();
                    current.conclusion = None;
                }
            }
            return Err(failed("GitHub did not answer".to_string()));
        }
        Ok(())
    }

    fn run_jobs(&self, _repo: &str, run: RunAttempt) -> Result<Vec<RunJob>, PortError> {
        self.workflow_reads.set(self.workflow_reads.get() + 1);
        if self.fail_workflow_reads.get() {
            return Err(failed("GitHub did not answer".to_string()));
        }
        Ok(self
            .run_jobs
            .borrow()
            .iter()
            .find(|(listed, _)| *listed == run)
            .map(|(_, jobs)| jobs.clone())
            .unwrap_or_default())
    }

    fn commit_runs(&self, _repo: &str, commit: &str) -> Result<Vec<CommitRun>, PortError> {
        *self
            .commit_run_reads
            .borrow_mut()
            .entry(commit.to_string())
            .or_default() += 1;
        if self.fail_workflow_reads.get() {
            return Err(failed("GitHub did not answer".to_string()));
        }
        Ok(self
            .commit_runs
            .borrow()
            .iter()
            .filter(|(on, _)| on == commit)
            .map(|(_, run)| run.clone())
            .collect())
    }

    fn open_prs(&self, _repo: &str, base: &str) -> Result<Vec<OpenPull>, PortError> {
        if self.fail_workflow_reads.get() {
            return Err(failed("GitHub did not answer".to_string()));
        }
        Ok(self
            .open_pulls
            .borrow()
            .iter()
            .filter(|(on, _)| on == base)
            .map(|(_, pull)| pull.clone())
            .collect())
    }

    fn run_artifact(
        &self,
        _repo: &str,
        run: RunAttempt,
        name: &str,
    ) -> Result<Option<ArtifactFiles>, PortError> {
        if self.fail_workflow_reads.get() {
            return Err(failed("GitHub did not answer".to_string()));
        }
        self.artifact_reads.set(self.artifact_reads.get() + 1);
        Ok(self
            .artifacts
            .borrow()
            .iter()
            .find(|(id, listed, _)| *id == run && listed == name)
            .map(|(_, _, files)| files.clone()))
    }

    fn post_ci_status(
        &self,
        _repo: &str,
        commit: &CommitSha,
        state: &str,
        description: &str,
    ) -> Result<(), PortError> {
        self.ci_statuses.borrow_mut().push((
            commit.clone(),
            state.to_string(),
            description.to_string(),
        ));
        Ok(())
    }

    fn base_ci(&self, _repo: &str) -> Result<BaseCi, PortError> {
        self.brief_reads.borrow_mut().push("base_ci");
        Ok(self.base.get())
    }

    fn base_commits(&self, _repo: &str, n: usize) -> Result<Vec<CommitSha>, PortError> {
        let commits = self
            .history
            .borrow()
            .iter()
            .take(n)
            .map(|(sha, _)| sha.clone())
            .collect();
        if let Some(next) = self.history_next.take() {
            *self.history.borrow_mut() = next;
        }
        let pending = self.on_history_read.take();
        match pending {
            Some((1, change)) => change(self),
            Some((nth, change)) => {
                *self.on_history_read.borrow_mut() = Some((nth - 1, change));
            }
            None => {}
        }
        Ok(commits)
    }

    /// The history down to `commit`, whole: no page limit.
    fn base_commits_from(
        &self,
        _repo: &str,
        commit: &str,
    ) -> Result<Option<Vec<CommitSha>>, PortError> {
        let history = self.history.borrow();
        let at = history
            .iter()
            .position(|(sha, _)| sha.0.starts_with(commit));
        Ok(at.map(|at| history[..=at].iter().map(|(sha, _)| sha.clone()).collect()))
    }

    fn commit_ci(&self, _repo: &str, commit: &str) -> Result<super::CommitCi, PortError> {
        let history = self.history.borrow();
        let found = history.iter().find(|(sha, _)| sha.0 == commit);
        Ok(found.map_or(super::CommitCi::Missing, |(_, ci)| ci.clone()))
    }

    /// The history's CI at `commit`: green, red when it ended, else pending.
    fn commit_main_state(
        &self,
        _repo: &str,
        commit: &str,
        _counted: &[String],
    ) -> Result<BaseCi, PortError> {
        let history = self.history.borrow();
        Ok(match history.iter().find(|(sha, _)| sha.0 == commit) {
            Some((_, super::CommitCi::Green)) => BaseCi::Green,
            Some((_, super::CommitCi::Ended(_))) => BaseCi::Red,
            _ => BaseCi::Pending,
        })
    }

    fn commit_check_passed(
        &self,
        _repo: &str,
        commit: &str,
        name: &str,
    ) -> Result<bool, PortError> {
        let unpassed = self.check_unpassed.borrow();
        Ok(!unpassed
            .iter()
            .any(|(sha, check)| sha == commit && check == name))
    }

    /// The history's CI at `commit` is green: every counted check is there.
    fn commit_passed(
        &self,
        repo: &str,
        commit: &str,
        counted: &[String],
    ) -> Result<bool, PortError> {
        Ok(self.commit_main_state(repo, commit, counted)? == BaseCi::Green)
    }

    fn commit_failed(&self, _repo: &str, commit: &str) -> Result<Vec<Check>, PortError> {
        Ok(self
            .commit_failed
            .borrow()
            .iter()
            .find(|(sha, _)| sha.0 == commit)
            .map(|(_, failed)| failed.clone())
            .unwrap_or_default())
    }

    fn last_finished_run(&self, _repo: &str) -> Result<Option<Vec<FinishedMainRun>>, PortError> {
        self.brief_reads.borrow_mut().push("last_finished_run");
        Ok(self.last_finished.borrow().clone())
    }

    /// The failed checks [`FakeCodeHost::set_main_red`] gave.
    fn base_failed(&self, _repo: &str) -> Result<Vec<Check>, PortError> {
        self.brief_reads.borrow_mut().push("base_failed");
        Ok(self.base_failed.borrow().1.clone())
    }

    fn allows_auto_merge(&self, repo: &str) -> Result<bool, PortError> {
        Ok(self
            .auto_merge
            .borrow()
            .iter()
            .any(|allowed| allowed == repo))
    }

    /// The head [`FakeCodeHost::set_main_red`] gave.
    fn base_head(&self, _repo: &str) -> Result<Option<CommitSha>, PortError> {
        self.brief_reads.borrow_mut().push("base_head");
        self.order.borrow_mut().push("base");
        if let Some(head) = self.base_heads.borrow_mut().pop_front() {
            return Ok(head);
        }
        Ok(self.base_failed.borrow().0.clone())
    }

    fn open_issues(&self, _repo: &str) -> Result<Vec<Issue>, PortError> {
        let mut open: Vec<Issue> = self
            .issues
            .borrow()
            .iter()
            .filter(|issue| self.issue_state(_repo, issue.number).ok() == Some(IssueState::Open))
            .cloned()
            .collect();
        open.sort_by_key(|issue| issue.number);
        Ok(open)
    }

    fn closed_issues(&self, _repo: &str) -> Result<Vec<Issue>, PortError> {
        let mut closed: Vec<Issue> = self
            .issues
            .borrow()
            .iter()
            .filter(|issue| self.issue_state(_repo, issue.number).ok() == Some(IssueState::Closed))
            .cloned()
            .collect();
        closed.sort_by_key(|issue| issue.number);
        Ok(closed)
    }

    /// As if the list were 100 a page.
    fn external_issue(
        &self,
        as_repo: &str,
        repo: &str,
        number: IssueNumber,
    ) -> Result<ExternalIssue, PortError> {
        let name = format!("{repo}#{number}");
        self.external_reads
            .borrow_mut()
            .push((as_repo.to_string(), name.clone()));
        self.externals
            .borrow()
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, found)| found.clone())
            .ok_or_else(|| failed(format!("{name}: GitHub answered 404")))
    }

    fn repo_comments(
        &self,
        _repo: &str,
        instead_of: usize,
    ) -> Result<Option<Vec<(IssueNumber, IssueComment)>>, PortError> {
        let mut all = self.issue_comments.borrow().clone();
        all.extend(self.comments.borrow().iter().map(|(issue, body)| {
            let comment = IssueComment {
                author: String::new(),
                body: body.clone(),
                url: String::new(),
                created_at: Timestamp(0),
            };
            (*issue, comment)
        }));
        Ok((all.len().div_ceil(100) <= instead_of).then_some(all))
    }

    fn issue_comments(
        &self,
        _repo: &str,
        issue: IssueNumber,
    ) -> Result<Vec<IssueComment>, PortError> {
        self.comment_reads.borrow_mut().push(issue);
        if self.failing_comments.get() == Some(issue) {
            return Err(failed("GitHub did not answer".to_string()));
        }
        // The comments a test added, then the marked ones `upsert_comment` wrote.
        let upserted = self.comments.borrow();
        Ok(self
            .issue_comments
            .borrow()
            .iter()
            .filter(|(n, _)| *n == issue)
            .map(|(_, comment)| comment.clone())
            .chain(
                upserted
                    .iter()
                    .filter(|(n, _)| *n == issue)
                    .map(|(_, body)| IssueComment {
                        author: String::new(),
                        body: body.clone(),
                        url: String::new(),
                        created_at: Timestamp(0),
                    }),
            )
            .collect())
    }

    /// The cursor is the change count, zero-padded so it sorts as text.
    fn issues_since(&self, repo: &str, since: Option<&str>) -> Result<Vec<PolledIssue>, PortError> {
        let mut changed: Vec<(u64, IssueNumber)> = self
            .updated
            .borrow()
            .iter()
            .map(|(issue, at)| (*at, *issue))
            .filter(|(at, _)| since.is_none_or(|since| self.updated_at(*at).as_str() >= since))
            .collect();
        changed.sort();
        changed
            .into_iter()
            .filter_map(|(at, number)| Some((at, self.issue(number)?)))
            .map(|(at, issue)| self.polled(repo, issue, at))
            .collect()
    }

    fn held_tokens(&self) -> Vec<String> {
        self.held.borrow().clone()
    }

    fn own_login(&self, _repo: &str) -> Result<String, PortError> {
        Ok(OWN_LOGIN.to_string())
    }

    fn polled_issue(&self, repo: &str, issue: IssueNumber) -> Result<PolledIssue, PortError> {
        let at = self
            .updated
            .borrow()
            .iter()
            .find(|(n, _)| *n == issue)
            .map(|(_, at)| *at);
        match (self.issue(issue), at) {
            (Some(found), Some(at)) => self.polled(repo, found, at),
            _ => Err(failed(format!("#{issue}: GitHub answered 404"))),
        }
    }

    fn create_issue(&self, new: &NewIssue) -> Result<IssueNumber, PortError> {
        let number = IssueNumber(
            self.issues
                .borrow()
                .iter()
                .map(|issue| issue.number.0)
                .max()
                .unwrap_or(0)
                + 1,
        );
        if let Some(title) = &new.milestone {
            self.milestones
                .borrow_mut()
                .entry(title.clone())
                .or_insert(false);
        }
        self.add_issue(Issue {
            number,
            title: new.title.clone(),
            body: new.body.clone(),
            labels: new.labels.clone(),
            milestone: new.milestone.clone(),
            author: OWN_LOGIN.to_string(),
        });
        if self.die_after_create.replace(false) {
            return Err(failed("the pass died after filing the issue".to_string()));
        }
        Ok(number)
    }

    fn write_issue(
        &self,
        _repo: &str,
        issue: IssueNumber,
        write: &IssueWrite,
    ) -> Result<(), PortError> {
        if self.issue(issue).is_none() {
            return Err(failed(format!("#{issue}: GitHub answered 404")));
        }
        self.issue_writes.borrow_mut().push((issue, write.clone()));
        if let Some(Some(title)) = &write.milestone {
            self.milestones
                .borrow_mut()
                .entry(title.clone())
                .or_insert(false);
        }
        self.edit_issue(issue, |found| {
            if let Some(title) = &write.title {
                found.title = title.clone();
            }
            if let Some(body) = &write.body {
                found.body = body.clone();
            }
            found
                .labels
                .retain(|label| !write.remove_labels.contains(label));
            for label in &write.add_labels {
                if !found.labels.contains(label) {
                    found.labels.push(label.clone());
                }
            }
            if let Some(milestone) = &write.milestone {
                found.milestone = milestone.clone();
            }
        });
        Ok(())
    }

    fn set_milestones_closed(
        &self,
        _repo: &str,
        closed: &std::collections::BTreeMap<String, bool>,
    ) -> Result<std::collections::BTreeSet<String>, PortError> {
        let mut found = std::collections::BTreeSet::new();
        for (title, is_closed) in self.milestones.borrow_mut().iter_mut() {
            let Some(&want) = closed.get(title) else {
                continue;
            };
            found.insert(title.clone());
            if want != *is_closed {
                *is_closed = want;
                self.milestone_writes
                    .borrow_mut()
                    .push((title.clone(), want));
            }
        }
        Ok(found)
    }

    fn upsert_comment(
        &self,
        _repo: &str,
        issue: IssueNumber,
        marker: &str,
        body: &str,
    ) -> Result<CommentWrite, PortError> {
        if self.fail_upsert.replace(false) {
            return Err(failed(format!("commenting on #{issue} failed")));
        }
        let text = format!("{marker}\n\n{body}");
        let mut comments = self.comments.borrow_mut();
        let found = comments
            .iter_mut()
            .find(|(on, posted)| *on == issue && posted.lines().next() == Some(marker));
        Ok(match found {
            Some((_, posted)) if *posted == text => CommentWrite::Unchanged,
            Some((_, posted)) => {
                *posted = text;
                CommentWrite::Edited
            }
            None => {
                comments.push((issue, text));
                CommentWrite::Posted
            }
        })
    }

    fn add_label(&self, _repo: &str, issue: IssueNumber, label: &str) -> Result<(), PortError> {
        self.relabel(issue, |labels| {
            if !labels.iter().any(|known| known == label) {
                labels.push(label.to_string());
            }
        })
    }

    fn remove_label(&self, _repo: &str, issue: IssueNumber, label: &str) -> Result<(), PortError> {
        if self.fail_remove_label.get() {
            return Err(failed(format!("#{issue}: removing {label} failed")));
        }
        self.relabel(issue, |labels| labels.retain(|known| known != label))
    }

    fn reopen_issue(&self, _repo: &str, issue: IssueNumber) -> Result<(), PortError> {
        if self.issue(issue).is_none() {
            return Err(failed(format!("#{issue}: GitHub answered 404")));
        }
        self.closed.borrow_mut().retain(|(n, _)| *n != issue);
        self.set_issue_state(issue, IssueState::Open);
        self.reopened.borrow_mut().push(issue);
        Ok(())
    }

    fn issue_labels(&self, _repo: &str, issue: IssueNumber) -> Result<Vec<String>, PortError> {
        self.issues
            .borrow()
            .iter()
            .find(|found| found.number == issue)
            .map(|found| found.labels.clone())
            .ok_or_else(|| failed(format!("#{issue}: no such issue")))
    }

    fn base_runs_since(&self, _repo: &str, since: Timestamp) -> Result<u32, PortError> {
        self.base_runs_asked.borrow_mut().push(since);
        self.base_runs
            .get()
            .ok_or_else(|| failed("listing the base branch's runs failed".to_string()))
    }

    fn issue_state(&self, _repo: &str, issue: IssueNumber) -> Result<IssueState, PortError> {
        if self.closed.borrow().iter().any(|(n, _)| *n == issue) {
            return Ok(IssueState::Closed);
        }
        if let Some((_, state)) = self.issue_states.borrow().iter().find(|(n, _)| *n == issue) {
            return Ok(*state);
        }
        match self
            .issues
            .borrow()
            .iter()
            .any(|known| known.number == issue)
        {
            true => Ok(IssueState::Open),
            // As the live adapter answers a 404: not proof of a close.
            false => Err(PortError::Failed {
                port: "github",
                message: format!("#{issue}: GitHub answered 404"),
            }),
        }
    }

    /// The unfinished checks of the PR at `reference`, each with run 1 on
    /// `ubuntu-latest`, as the live adapter's extra reads give them.
    fn pending_runs(&self, _repo: &str, reference: &str) -> Result<Vec<Check>, PortError> {
        let prs = self.prs.borrow();
        let found = prs.iter().rev().find(|pr| pr.head.0 == reference);
        Ok(found
            .into_iter()
            .flat_map(|pr| &pr.checks)
            .filter(|check| check.state == CheckState::Pending)
            .map(|check| Check {
                run: check.run.or(Some(RunAttempt { run: 1, attempt: 1 })),
                platform: Some("ubuntu-latest".to_string()),
                ..check.clone()
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PR at `c1` with one check, `lint`, in `state`, opened and approved.
    fn approved(github: &FakeCodeHost, state: CheckState) -> (PrNumber, CommitSha) {
        let head = CommitSha("c1".to_string());
        let pr = github
            .open_pr(&OpenPr {
                draft: false,
                labels: Vec::new(),
                repo: "example/widgets".to_string(),
                branch: "yard/t-1".to_string(),
                head: head.clone(),
                title: "t".to_string(),
                body: String::new(),
            })
            .unwrap();
        let mut snapshot = FakeCodeHost::snapshot(&head, state);
        snapshot.checks[0].name = "lint".to_string();
        github.set_pr(pr, snapshot).unwrap();
        github
            .post_status("example/widgets", &head, ReviewStatus::Approved)
            .unwrap();
        (pr, head)
    }

    #[test]
    fn find_pr_keeps_a_pr_from_the_tickets_fractional_second() {
        let github = FakeCodeHost::new();
        let (pr, _) = approved(&github, CheckState::Passed);
        github.set_pr_created(pr, Timestamp(1_000));
        assert_eq!(
            github
                .find_pr("example/widgets", "yard/t-1", Some(Timestamp(1_500)))
                .unwrap(),
            Some(pr)
        );
    }

    #[test]
    fn find_pr_filters_old_open_prs_before_selecting_open_else_latest() {
        let github = FakeCodeHost::new();
        let (old, head) = approved(&github, CheckState::Passed);
        let mut closed = FakeCodeHost::snapshot(&head, CheckState::Passed);
        closed.state = PrState::Closed;
        github.set_pr(old, closed.clone()).unwrap();
        github.set_pr_created(old, Timestamp(0));
        let (new, _) = approved(&github, CheckState::Passed);
        github.set_pr_created(new, Timestamp(2_000));
        github.set_pr(new, closed).unwrap();
        github
            .set_pr(old, FakeCodeHost::snapshot(&head, CheckState::Passed))
            .unwrap();
        assert_eq!(
            github.find_pr("example/widgets", "yard/t-1", None).unwrap(),
            Some(old)
        );
        assert_eq!(
            github
                .find_pr("example/widgets", "yard/t-1", Some(Timestamp(1_500)))
                .unwrap(),
            Some(new)
        );
    }

    #[test]
    fn a_red_check_nobody_requires_does_not_stop_a_merge() {
        let github = FakeCodeHost::new();
        let (pr, head) = approved(&github, CheckState::Failed);
        github
            .merge("example/widgets", pr, &head, &Squash::default())
            .unwrap();
    }

    #[test]
    fn a_required_check_that_is_not_passing_or_not_there_stops_a_merge() {
        let github = FakeCodeHost::new();
        let (pr, head) = approved(&github, CheckState::Failed);
        github.require_check("lint");
        let refused = github
            .merge("example/widgets", pr, &head, &Squash::default())
            .unwrap_err();
        assert!(
            matches!(refused, PortError::NotMergeable { .. }),
            "{refused}"
        );
        github
            .set_pr(pr, FakeCodeHost::snapshot(&head, CheckState::Passed))
            .unwrap();
        let refused = github
            .merge("example/widgets", pr, &head, &Squash::default())
            .unwrap_err();
        assert!(
            matches!(refused, PortError::NotMergeable { .. }),
            "{refused}"
        );
    }
}
