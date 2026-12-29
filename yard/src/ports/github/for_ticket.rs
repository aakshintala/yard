//! Per-ticket GitHub forwarding.
//! Edit this module when ticket-scoped forwarding changes.

use super::*;

/// A [`GitHub`] whose calls are made for one ticket.
pub(crate) struct ForTicket<'a> {
    pub(super) code_host: &'a dyn GitHub,
    pub(super) ticket: TicketId,
}

impl ForTicket<'_> {
    fn scoped<T>(&self, call: impl FnOnce(&dyn GitHub) -> T) -> T {
        self.code_host.set_ticket(Some(self.ticket));
        let result = call(self.code_host);
        self.code_host.set_ticket(None);
        result
    }
}

impl GitHub for ForTicket<'_> {
    fn open_pr(&self, request: &OpenPr) -> Result<PrNumber, PortError> {
        self.scoped(|github| github.open_pr(request))
    }

    fn find_pr(
        &self,
        repo: &str,
        branch: &str,
        created_since: Option<Timestamp>,
    ) -> Result<Option<PrNumber>, PortError> {
        self.scoped(|github| github.find_pr(repo, branch, created_since))
    }

    fn pr_state(&self, repo: &str, pr: PrNumber) -> Result<PrState, PortError> {
        self.scoped(|github| github.pr_state(repo, pr))
    }

    fn fetch_pr(&self, repo: &str, pr: PrNumber) -> Result<PrSnapshot, PortError> {
        self.scoped(|github| github.fetch_pr(repo, pr))
    }

    fn fetch_pr_within(
        &self,
        repo: &str,
        pr: PrNumber,
        within: std::time::Duration,
    ) -> Result<PrSnapshot, PortError> {
        self.scoped(|github| github.fetch_pr_within(repo, pr, within))
    }

    fn post_status(
        &self,
        repo: &str,
        commit: &CommitSha,
        status: ReviewStatus,
    ) -> Result<(), PortError> {
        self.scoped(|github| github.post_status(repo, commit, status))
    }

    fn pr_body(&self, repo: &str, pr: PrNumber) -> Result<Option<String>, PortError> {
        self.scoped(|github| github.pr_body(repo, pr))
    }

    fn set_pr_body(&self, repo: &str, pr: PrNumber, body: &str) -> Result<(), PortError> {
        self.scoped(|github| github.set_pr_body(repo, pr, body))
    }

    fn set_pr_title(&self, repo: &str, pr: PrNumber, title: &str) -> Result<(), PortError> {
        self.scoped(|github| github.set_pr_title(repo, pr, title))
    }

    fn mark_ready(&self, repo: &str, pr: PrNumber) -> Result<(), PortError> {
        self.scoped(|github| github.mark_ready(repo, pr))
    }

    fn merge(
        &self,
        repo: &str,
        pr: PrNumber,
        head: &CommitSha,
        squash: &Squash,
    ) -> Result<CommitSha, PortError> {
        self.scoped(|github| github.merge(repo, pr, head, squash))
    }

    fn merge_held(&self, repo: &str, pr: PrNumber) -> Result<(), PortError> {
        self.scoped(|github| github.merge_held(repo, pr))
    }

    fn merge_unless_lost(
        &self,
        repo: &str,
        pr: PrNumber,
        head: &CommitSha,
        squash: &Squash,
        watch: &Arc<LockWatch>,
    ) -> Result<CommitSha, PortError> {
        self.scoped(|github| github.merge_unless_lost(repo, pr, head, squash, watch))
    }

    fn post_resolution(
        &self,
        repo: &str,
        issue: IssueNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        self.scoped(|github| github.post_resolution(repo, issue, marker, body))
    }

    fn close_issue(
        &self,
        repo: &str,
        issue: IssueNumber,
        how: IssueClose,
    ) -> Result<(), PortError> {
        self.scoped(|github| github.close_issue(repo, issue, how))
    }

    fn close_pr(
        &self,
        repo: &str,
        pr: PrNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        self.scoped(|github| github.close_pr(repo, pr, marker, body))
    }

    fn rerun_failed(&self, repo: &str, commit: &CommitSha) -> Result<Rerun, PortError> {
        self.scoped(|github| github.rerun_failed(repo, commit))
    }

    fn past_reruns(&self, repo: &str, commit: &CommitSha) -> Result<Reruns, PortError> {
        self.scoped(|github| github.past_reruns(repo, commit))
    }

    fn job_failures(&self, repo: &str, commit: &CommitSha) -> Result<Vec<JobFailure>, PortError> {
        self.scoped(|github| github.job_failures(repo, commit))
    }

    fn failed_runs(&self, repo: &str, commit: &CommitSha) -> Result<FailedRuns, PortError> {
        self.scoped(|github| github.failed_runs(repo, commit))
    }

    fn rerun_failed_jobs(
        &self,
        repo: &str,
        commit: &CommitSha,
        runs: &[RunAttempt],
    ) -> Result<Rerun, PortError> {
        self.scoped(|github| github.rerun_failed_jobs(repo, commit, runs))
    }

    fn failed_logs(&self, repo: &str, commit: &CommitSha) -> Result<Vec<FailedLog>, PortError> {
        self.scoped(|github| github.failed_logs(repo, commit))
    }

    fn main_reading(&self, repo: &str) -> MainReading {
        self.scoped(|github| github.main_reading(repo))
    }

    fn ended_runs(
        &self,
        repo: &str,
        commit: &CommitSha,
        runs: &[RunAttempt],
    ) -> Result<Vec<RunAttempt>, PortError> {
        self.scoped(|github| github.ended_runs(repo, commit, runs))
    }

    fn ended_failed_logs(
        &self,
        repo: &str,
        commit: &CommitSha,
    ) -> Result<Vec<FailedLog>, PortError> {
        self.scoped(|github| github.ended_failed_logs(repo, commit))
    }

    fn base_ci(&self, repo: &str) -> Result<BaseCi, PortError> {
        self.scoped(|github| github.base_ci(repo))
    }

    fn open_issues(&self, repo: &str) -> Result<Vec<Issue>, PortError> {
        self.scoped(|github| github.open_issues(repo))
    }

    fn closed_issues(&self, repo: &str) -> Result<Vec<Issue>, PortError> {
        self.scoped(|github| github.closed_issues(repo))
    }

    fn issue_comments(
        &self,
        repo: &str,
        issue: IssueNumber,
    ) -> Result<Vec<IssueComment>, PortError> {
        self.scoped(|github| github.issue_comments(repo, issue))
    }

    fn external_issue(
        &self,
        as_repo: &str,
        repo: &str,
        number: IssueNumber,
    ) -> Result<ExternalIssue, PortError> {
        self.scoped(|github| github.external_issue(as_repo, repo, number))
    }

    fn repo_comments(
        &self,
        repo: &str,
        instead_of: usize,
    ) -> Result<Option<Vec<(IssueNumber, IssueComment)>>, PortError> {
        self.scoped(|github| github.repo_comments(repo, instead_of))
    }

    fn issue_state(&self, repo: &str, issue: IssueNumber) -> Result<IssueState, PortError> {
        self.scoped(|github| github.issue_state(repo, issue))
    }

    fn issue_labels(&self, repo: &str, issue: IssueNumber) -> Result<Vec<String>, PortError> {
        self.scoped(|github| github.issue_labels(repo, issue))
    }

    fn reopen_issue(&self, repo: &str, issue: IssueNumber) -> Result<(), PortError> {
        self.scoped(|github| github.reopen_issue(repo, issue))
    }

    fn base_runs_since(&self, repo: &str, since: Timestamp) -> Result<u32, PortError> {
        self.scoped(|github| github.base_runs_since(repo, since))
    }

    fn issues_since(&self, repo: &str, since: Option<&str>) -> Result<Vec<PolledIssue>, PortError> {
        self.scoped(|github| github.issues_since(repo, since))
    }

    fn polled_issue(&self, repo: &str, issue: IssueNumber) -> Result<PolledIssue, PortError> {
        self.scoped(|github| github.polled_issue(repo, issue))
    }

    fn create_issue(&self, issue: &NewIssue) -> Result<IssueNumber, PortError> {
        self.scoped(|github| github.create_issue(issue))
    }

    fn write_issue(
        &self,
        repo: &str,
        issue: IssueNumber,
        write: &IssueWrite,
    ) -> Result<(), PortError> {
        self.scoped(|github| github.write_issue(repo, issue, write))
    }

    fn set_milestones_closed(
        &self,
        repo: &str,
        closed: &BTreeMap<String, bool>,
    ) -> Result<BTreeSet<String>, PortError> {
        self.scoped(|github| github.set_milestones_closed(repo, closed))
    }

    fn upsert_comment(
        &self,
        repo: &str,
        issue: IssueNumber,
        marker: &str,
        body: &str,
    ) -> Result<CommentWrite, PortError> {
        self.scoped(|github| github.upsert_comment(repo, issue, marker, body))
    }

    fn add_label(&self, repo: &str, issue: IssueNumber, label: &str) -> Result<(), PortError> {
        self.scoped(|github| github.add_label(repo, issue, label))
    }

    fn remove_label(&self, repo: &str, issue: IssueNumber, label: &str) -> Result<(), PortError> {
        self.scoped(|github| github.remove_label(repo, issue, label))
    }

    fn base_finished_run(&self, repo: &str) -> Result<Vec<FinishedMainRun>, PortError> {
        self.scoped(|github| github.base_finished_run(repo))
    }

    fn last_finished_run(&self, repo: &str) -> Result<Option<Vec<FinishedMainRun>>, PortError> {
        self.scoped(|github| github.last_finished_run(repo))
    }

    fn finished_run_logs(
        &self,
        repo: &str,
        commit: &CommitSha,
        run: i64,
        attempt: u32,
    ) -> Result<Vec<FailedLog>, PortError> {
        self.scoped(|github| github.finished_run_logs(repo, commit, run, attempt))
    }

    fn base_failed(&self, repo: &str) -> Result<Vec<Check>, PortError> {
        self.scoped(|github| github.base_failed(repo))
    }

    fn base_head(&self, repo: &str) -> Result<Option<CommitSha>, PortError> {
        self.scoped(|github| github.base_head(repo))
    }

    fn allows_auto_merge(&self, repo: &str) -> Result<bool, PortError> {
        self.scoped(|github| github.allows_auto_merge(repo))
    }

    fn merged_pr(
        &self,
        repo: &str,
        commit: &CommitSha,
        pr: Option<PrNumber>,
    ) -> Result<Option<PrText>, PortError> {
        self.scoped(|github| github.merged_pr(repo, commit, pr))
    }

    fn active_runs(&self, repo: &str) -> Result<Vec<ActiveRun>, PortError> {
        self.scoped(|github| github.active_runs(repo))
    }

    fn cancel_run(&self, repo: &str, run: RunAttempt) -> Result<RunAttempt, PortError> {
        self.scoped(|github| github.cancel_run(repo, run))
    }

    fn rerun_run(&self, repo: &str, run: RunAttempt) -> Result<(), PortError> {
        self.scoped(|github| github.rerun_run(repo, run))
    }

    fn pending_runs(&self, repo: &str, reference: &str) -> Result<Vec<Check>, PortError> {
        self.scoped(|github| github.pending_runs(repo, reference))
    }

    fn workflow_runs(
        &self,
        repo: &str,
        workflow: &str,
        branch: &str,
    ) -> Result<Vec<WorkflowRun>, PortError> {
        self.scoped(|github| github.workflow_runs(repo, workflow, branch))
    }

    fn releases(&self, repo: &str) -> Result<Vec<crate::ports::github::Release>, PortError> {
        self.scoped(|github| github.releases(repo))
    }

    fn commit_contains(&self, repo: &str, tag: &str, commit: &str) -> Result<bool, PortError> {
        self.scoped(|github| github.commit_contains(repo, tag, commit))
    }

    fn workflow_run(&self, repo: &str, run: i64) -> Result<Option<WorkflowRun>, PortError> {
        self.scoped(|github| github.workflow_run(repo, run))
    }

    fn run_jobs(&self, repo: &str, run: RunAttempt) -> Result<Vec<RunJob>, PortError> {
        self.scoped(|github| github.run_jobs(repo, run))
    }

    fn main_state_cache(&self) -> Option<(&main_state_cache::MainStateCache, &str)> {
        self.code_host.main_state_cache()
    }

    fn base_reading(&self, repo: &str) -> Result<main_state_cache::BaseReading, PortError> {
        self.scoped(|github| github.base_reading(repo))
    }

    fn main_run_cache(&self) -> Option<&main_run_cache::MainRunCache> {
        self.code_host.main_run_cache()
    }

    fn commit_runs(&self, repo: &str, commit: &str) -> Result<Vec<CommitRun>, PortError> {
        self.scoped(|github| github.commit_runs(repo, commit))
    }

    fn open_prs(&self, repo: &str, base: &str) -> Result<Vec<OpenPull>, PortError> {
        self.scoped(|github| github.open_prs(repo, base))
    }

    fn run_artifact(
        &self,
        repo: &str,
        run: crate::ports::github::RunAttempt,
        name: &str,
    ) -> Result<Option<ArtifactFiles>, PortError> {
        self.scoped(|github| github.run_artifact(repo, run, name))
    }

    fn post_ci_status(
        &self,
        repo: &str,
        commit: &CommitSha,
        state: &str,
        description: &str,
    ) -> Result<(), PortError> {
        self.scoped(|github| github.post_ci_status(repo, commit, state, description))
    }

    fn base_commits(&self, repo: &str, n: usize) -> Result<Vec<CommitSha>, PortError> {
        self.scoped(|github| github.base_commits(repo, n))
    }

    fn base_commits_from(
        &self,
        repo: &str,
        commit: &str,
    ) -> Result<Option<Vec<CommitSha>>, PortError> {
        self.scoped(|github| github.base_commits_from(repo, commit))
    }

    fn commit_ci(&self, repo: &str, commit: &str) -> Result<CommitCi, PortError> {
        self.scoped(|github| github.commit_ci(repo, commit))
    }

    fn commit_main_state(
        &self,
        repo: &str,
        commit: &str,
        counted: &[String],
    ) -> Result<BaseCi, PortError> {
        self.scoped(|github| github.commit_main_state(repo, commit, counted))
    }

    fn commit_check_passed(&self, repo: &str, commit: &str, name: &str) -> Result<bool, PortError> {
        self.scoped(|github| github.commit_check_passed(repo, commit, name))
    }

    fn commit_passed(
        &self,
        repo: &str,
        commit: &str,
        counted: &[String],
    ) -> Result<bool, PortError> {
        self.scoped(|github| github.commit_passed(repo, commit, counted))
    }

    fn commit_failed(&self, repo: &str, commit: &str) -> Result<Vec<Check>, PortError> {
        self.scoped(|github| github.commit_failed(repo, commit))
    }
}
