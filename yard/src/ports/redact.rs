//! The one redaction pass every free-text field yard sends to GitHub goes
//! through (descriptions.md, section 4): PR titles and bodies, issue
//! comments, resolution notes and close reasons, whoever wrote them. It
//! works on values yardd knows, using the shared job-output secret remover,
//! and adds host and path privacy masks. The core definitions live in
//! `values::redact`; this module owns config assembly and the GitHub wrapper.

use std::path::PathBuf;

use crate::config::Config;
use crate::ports::PortError;
use crate::ports::github::{
    BaseCi, Check, FailedLog, GitHub, IssueClose, OpenPr, PrSnapshot, Rerun, Reruns, ReviewStatus,
    Squash,
};
use crate::types::{CommitSha, IssueNumber, PrNumber, TicketId, Timestamp};

pub(crate) use crate::values::redact::{Known, origin_host};
pub use crate::values::redact::{Masks, Redactor};

/// Config assembly for the lower redactor.
pub(crate) trait RedactorConfig<'a> {
    fn from_config(config: &Config, issued: Box<dyn Fn(&str) -> bool + 'a>) -> Redactor<'a>;
}

impl<'a> RedactorConfig<'a> for Redactor<'a> {
    /// The redactor for yardd's config ([`Known::from_config`]). `issued`
    /// says whether a word is a token yardd issued.
    fn from_config(config: &Config, issued: Box<dyn Fn(&str) -> bool + 'a>) -> Redactor<'a> {
        Redactor {
            known: Known::from_config(config),
            issued,
        }
    }
}

/// Config assembly for the lower known-secret record.
pub(crate) trait KnownConfig {
    fn from_config(config: &Config) -> Known;
}

impl KnownConfig for Known {
    /// The values for yardd's config: the token files it loads, the App
    /// keys, `YARD_TOKEN`, the configured hosts and the console's origin.
    fn from_config(config: &Config) -> Known {
        let mut files: Vec<PathBuf> = Vec::new();
        for github in config.github.iter() {
            files.extend(github.agents.key_path.clone());
            files.extend(github.reviewer.key_path.clone());
        }
        files.extend(config.client.token_file.clone());
        files.extend(
            config
                .hosts
                .values()
                .filter_map(|host| host.worker_token.clone()),
        );
        files.extend(
            config
                .rentals
                .values()
                .filter_map(|rental| rental.key_file()),
        );
        files.extend(
            config
                .network
                .iter()
                .filter_map(|network| network.key_file()),
        );
        let mut secrets: Vec<String> = Vec::new();
        for text in files
            .iter()
            .filter_map(|file| std::fs::read_to_string(file).ok())
        {
            secrets.extend(
                text.lines()
                    .map(str::trim)
                    .filter(|line| line.len() >= 16 && !line.starts_with("-----"))
                    .map(str::to_string),
            );
            secrets.push(text);
        }
        secrets.extend(std::env::var("YARD_TOKEN").ok());
        let mut hosts: Vec<String> = config.hosts.keys().cloned().collect();
        hosts.push(config.service.host.clone());
        hosts.extend(config.service.worker_listen.map(|at| at.ip().to_string()));
        if let Some(console) = &config.console {
            hosts.push(origin_host(console.origin.as_deref().unwrap_or_default()));
            hosts.extend(console.rp_id.clone());
        }
        Known::new(secrets, Some(&config.worktrees), hosts)
    }
}

/// A [`GitHub`] whose every free-text field is redacted before it is sent.
pub struct Redacting<'a> {
    pub code_host: &'a dyn GitHub,
    pub redactor: &'a Redactor<'a>,
    /// Told when the secret remover could not be built, and the send was
    /// refused: yard alerts the chief from it (descriptions.md, section 4).
    pub failed: &'a dyn Fn(),
}

impl Redacting<'_> {
    /// `text` redacted, with the tokens the GitHub adapter holds now: the
    /// text as GitHub receives it, which is also what a sync compares with.
    /// An error means it could not be cleaned, and nothing is sent.
    pub(crate) fn clean(&self, text: &str) -> Result<String, PortError> {
        self.redactor
            .redact_with(text, &self.code_host.held_tokens())
            .map_err(|error| {
                (self.failed)();
                PortError::Failed {
                    port: "github",
                    message: error.to_string(),
                }
            })
    }

    /// The squash commit's title and message, each redacted.
    fn squash(&self, squash: &Squash) -> Result<Squash, PortError> {
        Ok(Squash {
            title: self.clean(&squash.title)?,
            message: self.clean(&squash.message)?,
            method: squash.method,
        })
    }
}

impl GitHub for Redacting<'_> {
    fn main_state_cache(
        &self,
    ) -> Option<(
        &crate::ports::github::main_state_cache::MainStateCache,
        &str,
    )> {
        self.code_host.main_state_cache()
    }
    fn base_reading(
        &self,
        repo: &str,
    ) -> Result<crate::ports::github::main_state_cache::BaseReading, PortError> {
        self.code_host.base_reading(repo)
    }
    fn main_run_cache(&self) -> Option<&crate::ports::github::main_run_cache::MainRunCache> {
        self.code_host.main_run_cache()
    }
    fn open_pr(&self, request: &OpenPr) -> Result<PrNumber, PortError> {
        let request = OpenPr {
            title: self.clean(&request.title)?,
            body: self.clean(&request.body)?,
            ..request.clone()
        };
        self.code_host.open_pr(&request)
    }

    fn find_pr(
        &self,
        repo: &str,
        branch: &str,
        created_since: Option<Timestamp>,
    ) -> Result<Option<PrNumber>, PortError> {
        self.code_host.find_pr(repo, branch, created_since)
    }

    fn pr_state(
        &self,
        repo: &str,
        pr: PrNumber,
    ) -> Result<crate::ports::github::PrState, PortError> {
        self.code_host.pr_state(repo, pr)
    }

    fn fetch_pr(&self, repo: &str, pr: PrNumber) -> Result<PrSnapshot, PortError> {
        self.code_host.fetch_pr(repo, pr)
    }

    fn fetch_pr_within(
        &self,
        repo: &str,
        pr: PrNumber,
        within: std::time::Duration,
    ) -> Result<PrSnapshot, PortError> {
        self.code_host.fetch_pr_within(repo, pr, within)
    }

    fn post_status(
        &self,
        repo: &str,
        commit: &CommitSha,
        status: ReviewStatus,
    ) -> Result<(), PortError> {
        self.code_host.post_status(repo, commit, status)
    }

    fn pr_body(&self, repo: &str, pr: PrNumber) -> Result<Option<String>, PortError> {
        self.code_host.pr_body(repo, pr)
    }

    fn set_pr_body(&self, repo: &str, pr: PrNumber, body: &str) -> Result<(), PortError> {
        self.code_host.set_pr_body(repo, pr, &self.clean(body)?)
    }

    fn set_pr_title(&self, repo: &str, pr: PrNumber, title: &str) -> Result<(), PortError> {
        self.code_host.set_pr_title(repo, pr, &self.clean(title)?)
    }

    fn merge(
        &self,
        repo: &str,
        pr: PrNumber,
        head: &CommitSha,
        squash: &Squash,
    ) -> Result<CommitSha, PortError> {
        self.code_host.merge(repo, pr, head, &self.squash(squash)?)
    }

    fn mark_ready(&self, repo: &str, pr: PrNumber) -> Result<(), PortError> {
        self.code_host.mark_ready(repo, pr)
    }

    fn merge_held(&self, repo: &str, pr: PrNumber) -> Result<(), PortError> {
        self.code_host.merge_held(repo, pr)
    }

    fn merge_unless_lost(
        &self,
        repo: &str,
        pr: PrNumber,
        head: &CommitSha,
        squash: &Squash,
        watch: &std::sync::Arc<crate::types::LockWatch>,
    ) -> Result<CommitSha, PortError> {
        self.code_host
            .merge_unless_lost(repo, pr, head, &self.squash(squash)?, watch)
    }

    fn post_resolution(
        &self,
        repo: &str,
        issue: IssueNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        let body = self.clean(body)?;
        self.code_host.post_resolution(repo, issue, marker, &body)
    }

    fn close_issue(
        &self,
        repo: &str,
        issue: IssueNumber,
        how: IssueClose,
    ) -> Result<(), PortError> {
        self.code_host.close_issue(repo, issue, how)
    }

    fn close_pr(
        &self,
        repo: &str,
        pr: PrNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        self.code_host
            .close_pr(repo, pr, marker, &self.clean(body)?)
    }

    fn rerun_failed(&self, repo: &str, commit: &CommitSha) -> Result<Rerun, PortError> {
        self.code_host.rerun_failed(repo, commit)
    }

    fn past_reruns(&self, repo: &str, commit: &CommitSha) -> Result<Reruns, PortError> {
        self.code_host.past_reruns(repo, commit)
    }

    fn job_failures(
        &self,
        repo: &str,
        commit: &CommitSha,
    ) -> Result<Vec<crate::ports::github::JobFailure>, PortError> {
        self.code_host.job_failures(repo, commit)
    }

    fn failed_runs(
        &self,
        repo: &str,
        commit: &CommitSha,
    ) -> Result<crate::ports::github::FailedRuns, PortError> {
        self.code_host.failed_runs(repo, commit)
    }

    fn rerun_failed_jobs(
        &self,
        repo: &str,
        commit: &CommitSha,
        runs: &[crate::ports::github::RunAttempt],
    ) -> Result<Rerun, PortError> {
        self.code_host.rerun_failed_jobs(repo, commit, runs)
    }

    fn ended_runs(
        &self,
        repo: &str,
        commit: &CommitSha,
        runs: &[crate::ports::github::RunAttempt],
    ) -> Result<Vec<crate::ports::github::RunAttempt>, PortError> {
        self.code_host.ended_runs(repo, commit, runs)
    }

    fn ended_failed_logs(
        &self,
        repo: &str,
        commit: &CommitSha,
    ) -> Result<Vec<FailedLog>, PortError> {
        self.code_host.ended_failed_logs(repo, commit)
    }

    fn failed_logs(&self, repo: &str, commit: &CommitSha) -> Result<Vec<FailedLog>, PortError> {
        self.code_host.failed_logs(repo, commit)
    }

    fn main_reading(&self, repo: &str) -> crate::ports::github::MainReading {
        self.code_host.main_reading(repo)
    }

    fn base_ci(&self, repo: &str) -> Result<BaseCi, PortError> {
        self.code_host.base_ci(repo)
    }

    fn open_issues(&self, repo: &str) -> Result<Vec<crate::ports::github::Issue>, PortError> {
        self.code_host.open_issues(repo)
    }

    fn issue_comments(
        &self,
        repo: &str,
        issue: IssueNumber,
    ) -> Result<Vec<crate::ports::github::IssueComment>, PortError> {
        self.code_host.issue_comments(repo, issue)
    }

    fn external_issue(
        &self,
        as_repo: &str,
        repo: &str,
        number: IssueNumber,
    ) -> Result<crate::ports::github::ExternalIssue, PortError> {
        self.code_host.external_issue(as_repo, repo, number)
    }

    fn repo_comments(
        &self,
        repo: &str,
        instead_of: usize,
    ) -> Result<Option<Vec<(IssueNumber, crate::ports::github::IssueComment)>>, PortError> {
        self.code_host.repo_comments(repo, instead_of)
    }

    fn issue_state(
        &self,
        repo: &str,
        issue: IssueNumber,
    ) -> Result<crate::ports::github::IssueState, PortError> {
        self.code_host.issue_state(repo, issue)
    }

    fn issue_labels(&self, repo: &str, issue: IssueNumber) -> Result<Vec<String>, PortError> {
        self.code_host.issue_labels(repo, issue)
    }

    fn reopen_issue(&self, repo: &str, issue: IssueNumber) -> Result<(), PortError> {
        self.code_host.reopen_issue(repo, issue)
    }

    fn base_runs_since(
        &self,
        repo: &str,
        since: crate::types::Timestamp,
    ) -> Result<u32, PortError> {
        self.code_host.base_runs_since(repo, since)
    }

    fn issues_since(
        &self,
        repo: &str,
        since: Option<&str>,
    ) -> Result<Vec<crate::ports::github::PolledIssue>, PortError> {
        self.code_host.issues_since(repo, since)
    }

    fn own_login(&self, repo: &str) -> Result<String, PortError> {
        self.code_host.own_login(repo)
    }

    fn polled_issue(
        &self,
        repo: &str,
        issue: IssueNumber,
    ) -> Result<crate::ports::github::PolledIssue, PortError> {
        self.code_host.polled_issue(repo, issue)
    }

    fn create_issue(
        &self,
        issue: &crate::ports::github::NewIssue,
    ) -> Result<IssueNumber, PortError> {
        let issue = crate::ports::github::NewIssue {
            title: self.clean(&issue.title)?,
            body: self.clean(&issue.body)?,
            ..issue.clone()
        };
        self.code_host.create_issue(&issue)
    }

    fn write_issue(
        &self,
        repo: &str,
        issue: IssueNumber,
        write: &crate::ports::github::IssueWrite,
    ) -> Result<(), PortError> {
        let write = crate::ports::github::IssueWrite {
            title: write
                .title
                .as_deref()
                .map(|title| self.clean(title))
                .transpose()?,
            body: write
                .body
                .as_deref()
                .map(|body| self.clean(body))
                .transpose()?,
            ..write.clone()
        };
        self.code_host.write_issue(repo, issue, &write)
    }

    fn set_milestones_closed(
        &self,
        repo: &str,
        closed: &std::collections::BTreeMap<String, bool>,
    ) -> Result<std::collections::BTreeSet<String>, PortError> {
        self.code_host.set_milestones_closed(repo, closed)
    }

    fn upsert_comment(
        &self,
        repo: &str,
        issue: IssueNumber,
        marker: &str,
        body: &str,
    ) -> Result<crate::ports::github::CommentWrite, PortError> {
        self.code_host
            .upsert_comment(repo, issue, marker, &self.clean(body)?)
    }

    fn add_label(&self, repo: &str, issue: IssueNumber, label: &str) -> Result<(), PortError> {
        self.code_host.add_label(repo, issue, label)
    }

    fn remove_label(&self, repo: &str, issue: IssueNumber, label: &str) -> Result<(), PortError> {
        self.code_host.remove_label(repo, issue, label)
    }

    fn base_finished_run(
        &self,
        repo: &str,
    ) -> Result<Vec<crate::ports::github::FinishedMainRun>, PortError> {
        self.code_host.base_finished_run(repo)
    }

    fn last_finished_run(
        &self,
        repo: &str,
    ) -> Result<Option<Vec<crate::ports::github::FinishedMainRun>>, PortError> {
        self.code_host.last_finished_run(repo)
    }

    fn finished_run_logs(
        &self,
        repo: &str,
        commit: &CommitSha,
        run: i64,
        attempt: u32,
    ) -> Result<Vec<crate::ports::github::FailedLog>, PortError> {
        self.code_host.finished_run_logs(repo, commit, run, attempt)
    }

    fn base_failed(&self, repo: &str) -> Result<Vec<Check>, PortError> {
        self.code_host.base_failed(repo)
    }

    fn base_head(&self, repo: &str) -> Result<Option<CommitSha>, PortError> {
        self.code_host.base_head(repo)
    }

    fn allows_auto_merge(&self, repo: &str) -> Result<bool, PortError> {
        self.code_host.allows_auto_merge(repo)
    }

    fn merged_pr(
        &self,
        repo: &str,
        commit: &CommitSha,
        pr: Option<crate::types::PrNumber>,
    ) -> Result<Option<crate::ports::github::PrText>, PortError> {
        self.code_host.merged_pr(repo, commit, pr)
    }

    fn active_runs(&self, repo: &str) -> Result<Vec<crate::ports::github::ActiveRun>, PortError> {
        self.code_host.active_runs(repo)
    }

    fn cancel_run(
        &self,
        repo: &str,
        run: crate::ports::github::RunAttempt,
    ) -> Result<crate::ports::github::RunAttempt, PortError> {
        self.code_host.cancel_run(repo, run)
    }

    fn rerun_run(
        &self,
        repo: &str,
        run: crate::ports::github::RunAttempt,
    ) -> Result<(), PortError> {
        self.code_host.rerun_run(repo, run)
    }

    fn pending_runs(&self, repo: &str, reference: &str) -> Result<Vec<Check>, PortError> {
        self.code_host.pending_runs(repo, reference)
    }

    fn workflow_runs(
        &self,
        repo: &str,
        workflow: &str,
        branch: &str,
    ) -> Result<Vec<crate::ports::github::WorkflowRun>, PortError> {
        self.code_host.workflow_runs(repo, workflow, branch)
    }

    fn releases(&self, repo: &str) -> Result<Vec<crate::ports::github::Release>, PortError> {
        self.code_host.releases(repo)
    }

    fn commit_contains(&self, repo: &str, tag: &str, commit: &str) -> Result<bool, PortError> {
        self.code_host.commit_contains(repo, tag, commit)
    }

    fn workflow_run(
        &self,
        repo: &str,
        run: i64,
    ) -> Result<Option<crate::ports::github::WorkflowRun>, PortError> {
        self.code_host.workflow_run(repo, run)
    }

    fn run_jobs(
        &self,
        repo: &str,
        run: crate::ports::github::RunAttempt,
    ) -> Result<Vec<crate::ports::github::RunJob>, PortError> {
        self.code_host.run_jobs(repo, run)
    }

    fn commit_runs(
        &self,
        repo: &str,
        commit: &str,
    ) -> Result<Vec<crate::ports::github::CommitRun>, PortError> {
        self.code_host.commit_runs(repo, commit)
    }

    fn open_prs(
        &self,
        repo: &str,
        base: &str,
    ) -> Result<Vec<crate::ports::github::OpenPull>, PortError> {
        self.code_host.open_prs(repo, base)
    }

    fn run_artifact(
        &self,
        repo: &str,
        run: crate::ports::github::RunAttempt,
        name: &str,
    ) -> Result<Option<crate::ports::github::ArtifactFiles>, PortError> {
        self.code_host.run_artifact(repo, run, name)
    }

    fn post_ci_status(
        &self,
        repo: &str,
        commit: &CommitSha,
        state: &str,
        description: &str,
    ) -> Result<(), PortError> {
        self.code_host
            .post_ci_status(repo, commit, state, &self.clean(description)?)
    }

    fn base_commits(&self, repo: &str, n: usize) -> Result<Vec<CommitSha>, PortError> {
        self.code_host.base_commits(repo, n)
    }

    fn base_commits_from(
        &self,
        repo: &str,
        commit: &str,
    ) -> Result<Option<Vec<CommitSha>>, PortError> {
        self.code_host.base_commits_from(repo, commit)
    }

    fn commit_ci(
        &self,
        repo: &str,
        commit: &str,
    ) -> Result<crate::ports::github::CommitCi, PortError> {
        self.code_host.commit_ci(repo, commit)
    }

    fn commit_main_state(
        &self,
        repo: &str,
        commit: &str,
        counted: &[String],
    ) -> Result<crate::ports::github::BaseCi, PortError> {
        self.code_host.commit_main_state(repo, commit, counted)
    }

    fn commit_check_passed(&self, repo: &str, commit: &str, name: &str) -> Result<bool, PortError> {
        self.code_host.commit_check_passed(repo, commit, name)
    }

    fn commit_passed(
        &self,
        repo: &str,
        commit: &str,
        counted: &[String],
    ) -> Result<bool, PortError> {
        self.code_host.commit_passed(repo, commit, counted)
    }

    fn commit_failed(&self, repo: &str, commit: &str) -> Result<Vec<Check>, PortError> {
        self.code_host.commit_failed(repo, commit)
    }

    fn set_ticket(&self, ticket: Option<TicketId>) {
        self.code_host.set_ticket(ticket);
    }

    fn held_tokens(&self) -> Vec<String> {
        self.code_host.held_tokens()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outbound_text_removes_the_same_key_as_job_output() {
        let key = format!("sk-ant-{}", "a1B2".repeat(8));
        let text = format!("failure: {key}");
        let shared = crate::session_log::Redactor::new(
            &crate::session_log::LogRules::default(),
            Vec::new(),
            None,
        )
        .unwrap();
        assert_eq!(shared.remove_output(&text), "failure: [secret removed]");
        let outbound = Redactor::new(Vec::new(), Box::new(|_| false), None, Vec::new());
        assert_eq!(outbound.redact(&text).unwrap(), "failure: [secret removed]");
        let code_host = crate::ports::github::fake::FakeCodeHost::new();
        let github = Redacting {
            code_host: &code_host,
            redactor: &outbound,
            failed: &|| {},
        };
        github
            .upsert_comment("example/app", IssueNumber(1), "result", &text)
            .unwrap();
        assert_eq!(
            code_host.comments(),
            vec![(IssueNumber(1), "result\n\nfailure: [secret removed]".into())]
        );
    }
    #[test]
    fn a_failed_remover_sends_nothing_and_says_so() {
        let mut outbound = Redactor::new(Vec::new(), Box::new(|_| false), None, Vec::new());
        outbound.known = outbound.known.unbuildable();
        let code_host = crate::ports::github::fake::FakeCodeHost::new();
        let told = std::cell::Cell::new(0);
        let github = Redacting {
            code_host: &code_host,
            redactor: &outbound,
            failed: &|| told.set(told.get() + 1),
        };
        github
            .upsert_comment("example/app", IssueNumber(1), "result", "uncleaned text")
            .unwrap_err();
        assert_eq!(code_host.comments(), vec![]);
        assert_eq!(told.get(), 1);
    }
}
