//! The [`GitHub`] port on the live adapter.

use super::*;
use crate::ports::github::reader::reading;

impl LiveGitHub {
    /// A PR already open for the branch takes the request's title and body in
    /// one call: an earlier pass may have died with an edit unsaid.
    pub(super) fn update_pr(&self, request: &OpenPr, pr: PrNumber) -> Result<(), PortError> {
        let repo = &request.repo;
        self.call(
            App::Agents,
            repo,
            "PATCH",
            "/repos/{owner}/{repo}/pulls/{pull_number}",
            &format!("/repos/{repo}/pulls/{pr}"),
            Some(&json!({ "title": request.title, "body": request.body })),
        )?
        .expect_ok(&format!("set the title and body of #{pr}"))?;
        Ok(())
    }

    /// Put `request.labels` on `pr`. GitHub adds to the labels already
    /// there, so a second call changes nothing.
    pub(super) fn label_pr(&self, request: &OpenPr, pr: PrNumber) -> Result<(), PortError> {
        if request.labels.is_empty() {
            return Ok(());
        }
        let repo = &request.repo;
        self.call(
            App::Agents,
            repo,
            "POST",
            "/repos/{owner}/{repo}/issues/{issue_number}/labels",
            &format!("/repos/{repo}/issues/{pr}/labels"),
            Some(&json!({ "labels": request.labels })),
        )?
        .expect_ok(&format!("label #{pr}"))?;
        Ok(())
    }

    /// The permissions the agents App's installation on `repo` was granted,
    /// as GitHub names them (`pull_requests` → `write`). Read with the App's
    /// JWT, so it needs no installation token.
    pub(crate) fn installation_permissions(
        &self,
        repo: &str,
    ) -> Result<std::collections::BTreeMap<String, String>, PortError> {
        #[derive(Deserialize)]
        struct Installation {
            #[serde(default)]
            permissions: std::collections::BTreeMap<String, String>,
        }
        let what = format!("read the installation on {repo}");
        let installation: Installation = self
            .send_as_app(
                App::Agents,
                "GET",
                "/repos/{owner}/{repo}/installation",
                &format!("/repos/{repo}/installation"),
                None,
            )?
            .expect_ok(&what)?
            .json(&what)?;
        Ok(installation.permissions)
    }
}

/// A workflow run as GitHub lists or reads it.
#[derive(Deserialize)]
struct ListedRun {
    id: i64,
    #[serde(default)]
    run_attempt: Option<u32>,
    #[serde(default)]
    event: String,
    #[serde(default)]
    head_branch: Option<String>,
    status: String,
    conclusion: Option<String>,
    created_at: String,
    #[serde(default)]
    html_url: String,
}

impl ListedRun {
    fn read(self, what: &str) -> Result<super::super::WorkflowRun, PortError> {
        let created_at = crate::store::parse_stamp(&self.created_at)
            .ok_or_else(|| failed(format!("{what}: run {} has no creation time", self.id)))?;
        Ok(super::super::WorkflowRun {
            id: self.id,
            attempt: self.run_attempt.unwrap_or(1),
            event: self.event,
            branch: self.head_branch.unwrap_or_default(),
            status: self.status,
            conclusion: self.conclusion,
            created_at,
            url: self.html_url,
        })
    }
}

impl GitHub for LiveGitHub {
    fn main_state_cache(
        &self,
    ) -> Option<(
        &crate::ports::github::main_state_cache::MainStateCache,
        &str,
    )> {
        Some((&self.cache.state.main_state, &self.config.base_branch))
    }
    fn base_reading(
        &self,
        repo: &str,
    ) -> Result<crate::ports::github::main_state_cache::BaseReading, PortError> {
        let _reading = reading("base_reading");
        self.read_base_reading(repo)
    }
    fn main_run_cache(&self) -> Option<&crate::ports::github::main_run_cache::MainRunCache> {
        Some(&self.cache.state.main_verdict_runs)
    }
    fn open_pr(&self, request: &OpenPr) -> Result<PrNumber, PortError> {
        let _reading = reading("open_pr");
        if let Some(pr) = self.find_open_pr(request)? {
            self.update_pr(request, pr)?;
            self.label_pr(request, pr)?;
            return Ok(pr);
        }
        let what = format!("open a PR from {}", request.branch);
        let repo = &request.repo;
        let answer = self.call(
            App::Agents,
            repo,
            "POST",
            "/repos/{owner}/{repo}/pulls",
            &format!("/repos/{repo}/pulls"),
            Some(&json!({
                "title": request.title,
                "body": request.body,
                "head": request.branch,
                "base": self.config.base_branch,
                "draft": request.draft,
            })),
        )?;
        // Another caller opened the PR between our look and our create.
        if answer.status == 422
            && answer
                .body
                .to_lowercase()
                .contains("pull request already exists")
            && let Some(pr) = self.find_open_pr(request)?
        {
            self.update_pr(request, pr)?;
            self.label_pr(request, pr)?;
            return Ok(pr);
        }
        let created: Pull = answer.expect_ok(&what)?.json(&what)?;
        let pr = PrNumber(created.number);
        self.label_pr(request, pr)?;
        Ok(pr)
    }

    /// Two calls: the PR, for its node id and whether it is still a draft,
    /// then GraphQL's `markPullRequestReadyForReview`; REST has no call for
    /// it. A PR already ready gets only the first.
    fn mark_ready(&self, repo: &str, pr: PrNumber) -> Result<(), PortError> {
        let _reading = reading("mark_ready");
        let what = format!("mark #{pr} ready");
        let pull: Pull = self
            .call(
                App::Agents,
                repo,
                "GET",
                "/repos/{owner}/{repo}/pulls/{pull_number}",
                &format!("/repos/{repo}/pulls/{pr}"),
                None,
            )?
            .expect_ok(&what)?
            .json(&what)?;
        if !pull.draft {
            return Ok(());
        }
        let answer = self
            .call(
                App::Agents,
                repo,
                "POST",
                "/graphql",
                "/graphql",
                Some(&json!({
                    "query": "mutation($id: ID!) { markPullRequestReadyForReview(input: {pullRequestId: $id}) { pullRequest { isDraft } } }",
                    "variables": { "id": pull.node_id },
                })),
            )?
            .expect_ok(&what)?;
        // GraphQL answers 200 with an `errors` list when it refuses.
        #[derive(Deserialize)]
        struct Errors {
            #[serde(default)]
            errors: Vec<GraphqlError>,
        }
        #[derive(Deserialize)]
        struct GraphqlError {
            message: String,
        }
        let errors: Errors = answer.json(&what)?;
        if errors.errors.is_empty() {
            return Ok(());
        }
        let messages: Vec<String> = errors.errors.into_iter().map(|e| e.message).collect();
        Err(failed(format!(
            "{what}: GitHub answered {}: {}",
            answer.status,
            messages.join("; ")
        )))
    }

    fn pr_body(&self, repo: &str, pr: PrNumber) -> Result<Option<String>, PortError> {
        #[derive(Deserialize)]
        struct Body {
            body: Option<String>,
        }
        let what = format!("read #{pr}'s body");
        let answer: Body = self
            .call(
                App::Agents,
                repo,
                "GET",
                "/repos/{owner}/{repo}/pulls/{pull_number}",
                &format!("/repos/{repo}/pulls/{pr}"),
                None,
            )?
            .expect_ok(&what)?
            .json(&what)?;
        Ok(answer.body)
    }

    fn set_pr_body(&self, repo: &str, pr: PrNumber, body: &str) -> Result<(), PortError> {
        self.call(
            App::Agents,
            repo,
            "PATCH",
            "/repos/{owner}/{repo}/pulls/{pull_number}",
            &format!("/repos/{repo}/pulls/{pr}"),
            Some(&json!({ "body": body })),
        )?
        .expect_ok(&format!("set the body of #{pr}"))?;
        Ok(())
    }

    fn set_pr_title(&self, repo: &str, pr: PrNumber, title: &str) -> Result<(), PortError> {
        self.call(
            App::Agents,
            repo,
            "PATCH",
            "/repos/{owner}/{repo}/pulls/{pull_number}",
            &format!("/repos/{repo}/pulls/{pr}"),
            Some(&json!({ "title": title })),
        )?
        .expect_ok(&format!("set the title of #{pr}"))?;
        Ok(())
    }

    fn find_pr(
        &self,
        repo: &str,
        branch: &str,
        created_since: Option<Timestamp>,
    ) -> Result<Option<PrNumber>, PortError> {
        let pulls = self.pulls(repo, branch, "all")?;
        let mut eligible = Vec::new();
        for pull in pulls {
            if let Some(since) = created_since {
                let stamp = pull
                    .created_at
                    .as_deref()
                    .and_then(crate::store::parse_stamp)
                    .ok_or_else(|| PortError::Failed {
                        port: "GitHub",
                        message: format!("PR #{} has no readable creation time", pull.number),
                    })?;
                if stamp.0 < since.0.div_euclid(1_000) * 1_000 {
                    continue;
                }
            }
            eligible.push(pull);
        }
        let open = eligible.iter().find(|pull| pull.state == "open");
        Ok(open.or(eligible.first()).map(|pull| PrNumber(pull.number)))
    }

    /// Three calls: the PR, then the check runs and the commit statuses on
    /// its head, plus one more for each further page of 100. The REST API has
    /// no one call that returns all three.
    fn pr_state(&self, repo: &str, pr: PrNumber) -> Result<PrState, PortError> {
        #[derive(Deserialize)]
        struct State {
            state: String,
            merged_at: Option<String>,
        }
        let _reading = reading("pr_state");
        let what = format!("read #{pr}'s state");
        let pull: State = self
            .call(
                App::Agents,
                repo,
                "GET",
                "/repos/{owner}/{repo}/pulls/{pull_number}",
                &format!("/repos/{repo}/pulls/{pr}"),
                None,
            )?
            .expect_ok(&what)?
            .json(&what)?;
        Ok(match (pull.state.as_str(), pull.merged_at.is_some()) {
            (_, true) => PrState::Merged,
            ("open", false) => PrState::Open,
            _ => PrState::Closed,
        })
    }

    fn fetch_pr(&self, repo: &str, pr: PrNumber) -> Result<PrSnapshot, PortError> {
        let _reading = reading("fetch_pr");
        let what = format!("read #{pr}");
        let pull: Pull = self
            .call(
                App::Agents,
                repo,
                "GET",
                "/repos/{owner}/{repo}/pulls/{pull_number}",
                &format!("/repos/{repo}/pulls/{pr}"),
                None,
            )?
            .expect_ok(&what)?
            .json(&what)?;
        let head = pull.head.sha;
        let checks = self.checks(repo, &head)?;
        let state = match (pull.state.as_str(), pull.merged_at.is_some()) {
            (_, true) => PrState::Merged,
            ("open", false) => PrState::Open,
            _ => PrState::Closed,
        };
        Ok(PrSnapshot {
            head: CommitSha(head),
            state,
            checks,
            mergeable: mergeable(pull.mergeable, pull.mergeable_state.as_deref()),
            merge_commit: pull
                .merge_commit_sha
                .filter(|_| state == PrState::Merged)
                .map(CommitSha),
            behind: pull.mergeable_state.as_deref() == Some("behind"),
            draft: pull.draft,
        })
    }

    fn fetch_pr_within(
        &self,
        repo: &str,
        pr: PrNumber,
        within: Duration,
    ) -> Result<PrSnapshot, PortError> {
        self.within.set(Some((self.clock.now(), within)));
        let result = self.fetch_pr(repo, pr);
        self.within.set(None);
        result
    }

    fn post_status(
        &self,
        repo: &str,
        commit: &CommitSha,
        status: ReviewStatus,
    ) -> Result<(), PortError> {
        let (state, description) = match status {
            ReviewStatus::Approved => ("success", "Approved by the yard review"),
        };
        self.gated(|| {
            self.call(
                App::Reviewer,
                repo,
                "POST",
                "/repos/{owner}/{repo}/statuses/{sha}",
                &format!("/repos/{repo}/statuses/{commit}"),
                Some(&json!({
                    "state": state,
                    "context": REVIEW_CONTEXT,
                    "description": description,
                })),
            )
        })?
        .expect_ok(&format!("post the review status on {commit}"))?;
        Ok(())
    }

    /// Merge by `squash.method` only if the head is still `head`. GitHub answers 409 when
    /// the head moved and 405 when the PR cannot be merged, and 403 naming a
    /// workflow when the PR changes one and the App lacks `workflows` (t-909).
    /// A request that went and got no answer, a 5xx or an unreadable one is
    /// [`PortError::Unknown`], and is not sent again.
    fn merge(
        &self,
        repo: &str,
        pr: PrNumber,
        head: &CommitSha,
        squash: &Squash,
    ) -> Result<CommitSha, PortError> {
        let _reading = reading("merge");
        let _moved = self.cache.state.main_state.forget_after(repo);
        #[derive(Deserialize)]
        struct Merged {
            sha: String,
        }
        let answer = self.gated(|| {
            self.call(
                App::Agents,
                repo,
                "PUT",
                super::request::MERGE_ROUTE,
                &format!("/repos/{repo}/pulls/{pr}/merge"),
                Some(&json!({
                    "merge_method": squash.method.as_str(),
                    "sha": head.0,
                    "commit_title": squash.title,
                    "commit_message": squash.message,
                })),
            )
        })?;
        let message = || format!("#{pr} at {head}: {}", answer.message());
        match answer.status {
            409 => Err(PortError::HeadMoved {
                port: "github",
                message: message(),
            }),
            405 => Err(PortError::NotMergeable {
                port: "github",
                message: message(),
            }),
            403 if refuses_workflow(&answer.message()) => Err(PortError::WorkflowRefused {
                port: "github",
                message: message(),
            }),
            _ => {
                let what = format!("merge #{pr}");
                // A success that cannot be read says nothing of the merge.
                let merged: Merged = answer
                    .expect_ok(&what)?
                    .json(&what)
                    .map_err(|error| unknown(error.to_string()))?;
                Ok(CommitSha(merged.sha))
            }
        }
    }

    fn merge_unless_lost(
        &self,
        repo: &str,
        pr: PrNumber,
        head: &CommitSha,
        squash: &Squash,
        watch: &Arc<LockWatch>,
    ) -> Result<CommitSha, PortError> {
        *self.watch.borrow_mut() = Some(watch.clone());
        let merged = self.merge(repo, pr, head, squash);
        *self.watch.borrow_mut() = None;
        merged
    }

    /// Reads the issue's comments, a page of 100 at a time, and posts only
    /// when none is the agents App's own with `marker` as its first line.
    /// Anyone can write the marker into a comment, so neither a comment by
    /// another author nor a marker that is only quoted or mentioned counts.
    fn post_resolution(
        &self,
        repo: &str,
        issue: IssueNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        self.post_once(repo, issue, marker, body)
    }

    fn upsert_comment(
        &self,
        repo: &str,
        issue: IssueNumber,
        marker: &str,
        body: &str,
    ) -> Result<CommentWrite, PortError> {
        let text = format!("{marker}\n\n{body}");
        match self.marked_comment(repo, issue, marker)? {
            Some((_, posted)) if posted == text => Ok(CommentWrite::Unchanged),
            Some((id, _)) => {
                self.call(
                    App::Agents,
                    repo,
                    "PATCH",
                    "/repos/{owner}/{repo}/issues/comments/{comment_id}",
                    &format!("/repos/{repo}/issues/comments/{id}"),
                    Some(&json!({ "body": text })),
                )?
                .expect_ok(&format!("edit comment {id} on #{issue}"))?;
                Ok(CommentWrite::Edited)
            }
            None => {
                self.post_comment(repo, issue, &text)?;
                Ok(CommentWrite::Posted)
            }
        }
    }

    fn add_label(&self, repo: &str, issue: IssueNumber, label: &str) -> Result<(), PortError> {
        self.call(
            App::Agents,
            repo,
            "POST",
            "/repos/{owner}/{repo}/issues/{issue_number}/labels",
            &format!("/repos/{repo}/issues/{issue}/labels"),
            Some(&json!({ "labels": [label] })),
        )?
        .expect_ok(&format!("label #{issue} {label}"))?;
        Ok(())
    }

    /// A 404 is a label the issue does not carry: removed, as asked.
    fn remove_label(&self, repo: &str, issue: IssueNumber, label: &str) -> Result<(), PortError> {
        let answer = self.call(
            App::Agents,
            repo,
            "DELETE",
            "/repos/{owner}/{repo}/issues/{issue_number}/labels/{name}",
            &format!("/repos/{repo}/issues/{issue}/labels/{}", encode(label)),
            None,
        )?;
        if answer.status == 404 {
            return Ok(());
        }
        answer.expect_ok(&format!("take {label} off #{issue}"))?;
        Ok(())
    }

    fn close_pr(
        &self,
        repo: &str,
        pr: PrNumber,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        self.post_once(repo, pr, marker, body)?;
        self.call(
            App::Agents,
            repo,
            "PATCH",
            "/repos/{owner}/{repo}/pulls/{pull_number}",
            &format!("/repos/{repo}/pulls/{pr}"),
            Some(&json!({ "state": "closed" })),
        )?
        .expect_ok(&format!("close #{pr}"))?;
        Ok(())
    }

    fn close_issue(
        &self,
        repo: &str,
        issue: IssueNumber,
        how: IssueClose,
    ) -> Result<(), PortError> {
        let reason = match how {
            IssueClose::Completed => "completed",
            IssueClose::NotPlanned => "not_planned",
        };
        self.call(
            App::Agents,
            repo,
            "PATCH",
            "/repos/{owner}/{repo}/issues/{issue_number}",
            &format!("/repos/{repo}/issues/{issue}"),
            Some(&json!({ "state": "closed", "state_reason": reason })),
        )?
        .expect_ok(&format!("close #{issue}"))?;
        Ok(())
    }

    /// Lists the Actions runs on `commit`, every page. While a run on its
    /// first attempt has a failed job but has not completed, asks for
    /// nothing. Otherwise, for each run that failed on its first attempt and
    /// each run on a later attempt, reads the logs of the first attempt's
    /// failed jobs; then asks for a rerun of the failed jobs of each run that
    /// failed and is still on its first attempt. A run on a later attempt has
    /// been rerun already and is not rerun again. A log that cannot be had
    /// (an expired one) names no tests: its job is named
    /// `job:<workflow>/<job>`. GitHub refusing a
    /// rerun (403, 404 or 422), or no run to rerun, is [`Rerun::Refused`]:
    /// for a refusal, `<status>: <message>`.
    fn rerun_failed(&self, repo: &str, commit: &CommitSha) -> Result<Rerun, PortError> {
        let _moved = self.cache.state.main_state.forget_after(repo);
        let runs = self.ci_runs(repo, commit)?;
        for run in &runs {
            if run.run_attempt == 1
                && !finished(&run.status, run.conclusion.as_deref())
                && self
                    .jobs(repo, run.id, 1)?
                    .iter()
                    .any(|job| job.failed(false))
            {
                return Ok(Rerun::NotYet);
            }
        }
        let mut requested = Vec::new();
        let mut tests: Vec<String> = Vec::new();
        for run in runs {
            let first_failed =
                run.run_attempt == 1 && failed_conclusion(&run.status, run.conclusion.as_deref());
            if !first_failed && run.run_attempt == 1 {
                continue;
            }
            let id = run.id;
            self.first_attempt_tests(repo, &run, &mut tests)?;
            let mut attempt = run.run_attempt;
            if first_failed {
                let answer = self.call(
                    App::Agents,
                    repo,
                    "POST",
                    "/repos/{owner}/{repo}/actions/runs/{run_id}/rerun-failed-jobs",
                    &format!("/repos/{repo}/actions/runs/{id}/rerun-failed-jobs"),
                    Some(&json!({})),
                )?;
                if matches!(answer.status, 403 | 404 | 422) {
                    return Ok(Rerun::Refused(format!(
                        "{}: {}",
                        answer.status,
                        answer.message()
                    )));
                }
                answer.expect_ok(&format!("rerun the failed jobs of CI run {id}"))?;
                attempt += 1;
            }
            requested.push(RunAttempt { run: id, attempt });
        }
        if requested.is_empty() {
            return Ok(Rerun::Refused(format!(
                "no failed GitHub Actions run on {commit} to rerun"
            )));
        }
        Ok(Rerun::Requested {
            runs: requested,
            tests,
        })
    }

    /// Lists the Actions runs on `commit`, every page, and keeps those past
    /// their first attempt, with the tests the logs of their first attempts'
    /// failed jobs name. Asks for no rerun.
    fn past_reruns(&self, repo: &str, commit: &CommitSha) -> Result<Reruns, PortError> {
        let mut found = Reruns::default();
        for run in self.ci_runs(repo, commit)? {
            if run.run_attempt > 1 {
                self.first_attempt_tests(repo, &run, &mut found.tests)?;
                found.runs.push(RunAttempt {
                    run: run.id,
                    attempt: run.run_attempt,
                });
            }
        }
        Ok(found)
    }

    fn job_failures(&self, repo: &str, commit: &CommitSha) -> Result<Vec<JobFailure>, PortError> {
        self.every_job_failure(repo, commit)
    }

    /// Lists the Actions runs on `commit`, every page. While a run that has
    /// not completed has a failed job at its latest attempt, answers
    /// [`FailedRuns::NotDone`]; otherwise each failed run at its latest
    /// attempt. Asks for no rerun.
    fn failed_runs(&self, repo: &str, commit: &CommitSha) -> Result<FailedRuns, PortError> {
        let mut failed = Vec::new();
        for run in self.ci_runs(repo, commit)? {
            if !finished(&run.status, run.conclusion.as_deref()) {
                let jobs = self.jobs(repo, run.id, run.run_attempt)?;
                if jobs.iter().any(|job| job.failed(false)) {
                    return Ok(FailedRuns::NotDone);
                }
                continue;
            }
            if failed_conclusion(&run.status, run.conclusion.as_deref()) {
                failed.push(RunAttempt {
                    run: run.id,
                    attempt: run.run_attempt,
                });
            }
        }
        Ok(FailedRuns::Done(failed))
    }

    /// Lists the Actions runs on `commit`, every page, and asks for a rerun
    /// of the failed jobs of each of `runs`, at whatever attempt it is on:
    /// one `rerun-failed-jobs` per run, which GitHub takes on any attempt
    /// of a completed run and answers by raising its `run_attempt`. A 422
    /// is read back: a run that is no longer completed, or is past the
    /// attempt asked of, took a rerun already and is reported at its
    /// current attempt, as is a run listed past it, with no request. Any
    /// other 403, 404 or 422 is [`Rerun::Refused`]. A run of `runs` not
    /// listed on `commit` is refused too.
    fn rerun_failed_jobs(
        &self,
        repo: &str,
        commit: &CommitSha,
        runs: &[RunAttempt],
    ) -> Result<Rerun, PortError> {
        let _moved = self.cache.state.main_state.forget_after(repo);
        let listed = self.ci_runs(repo, commit)?;
        let mut requested = Vec::new();
        let mut tests: Vec<String> = Vec::new();
        for asked in runs {
            let id = asked.run;
            let Some(run) = listed.iter().find(|run| run.id == id) else {
                return Ok(Rerun::Refused(format!(
                    "no CI run {id} on {commit} to rerun"
                )));
            };
            self.first_attempt_tests(repo, run, &mut tests)?;
            if run.run_attempt > asked.attempt {
                requested.push(RunAttempt {
                    run: id,
                    attempt: run.run_attempt,
                });
                continue;
            }
            let answer = self.call(
                App::Agents,
                repo,
                "POST",
                "/repos/{owner}/{repo}/actions/runs/{run_id}/rerun-failed-jobs",
                &format!("/repos/{repo}/actions/runs/{id}/rerun-failed-jobs"),
                Some(&json!({})),
            )?;
            if answer.status == 422 {
                let what = format!("read CI run {id}");
                let now: CiRun = self
                    .call(
                        App::Agents,
                        repo,
                        "GET",
                        "/repos/{owner}/{repo}/actions/runs/{run_id}",
                        &format!("/repos/{repo}/actions/runs/{id}"),
                        None,
                    )?
                    .expect_ok(&what)?
                    .json(&what)?;
                let running = !finished(&now.status, now.conclusion.as_deref());
                if running || now.run_attempt > asked.attempt {
                    requested.push(RunAttempt {
                        run: id,
                        attempt: now.run_attempt,
                    });
                    continue;
                }
            }
            if matches!(answer.status, 403 | 404 | 422) {
                return Ok(Rerun::Refused(format!(
                    "{}: {}",
                    answer.status,
                    answer.message()
                )));
            }
            answer.expect_ok(&format!("rerun the failed jobs of CI run {id}"))?;
            requested.push(RunAttempt {
                run: id,
                attempt: run.run_attempt + 1,
            });
        }
        if requested.is_empty() {
            return Ok(Rerun::Refused(format!(
                "no failed GitHub Actions run on {commit} to rerun"
            )));
        }
        Ok(Rerun::Requested {
            runs: requested,
            tests,
        })
    }

    fn ended_runs(
        &self,
        repo: &str,
        commit: &CommitSha,
        runs: &[RunAttempt],
    ) -> Result<Vec<RunAttempt>, PortError> {
        let listed = self.ci_runs(repo, commit)?;
        let ended = |asked: &RunAttempt| {
            listed.iter().any(|run| {
                run.id == asked.run
                    && run.run_attempt >= asked.attempt
                    && finished(&run.status, run.conclusion.as_deref())
            })
        };
        Ok(runs.iter().copied().filter(ended).collect())
    }

    fn failed_logs(&self, repo: &str, commit: &CommitSha) -> Result<Vec<FailedLog>, PortError> {
        self.job_logs(repo, commit, true)
    }

    fn finished_run_logs(
        &self,
        repo: &str,
        _commit: &CommitSha,
        run: i64,
        attempt: u32,
    ) -> Result<Vec<FailedLog>, PortError> {
        self.read_run_logs(repo, run, attempt)
    }

    fn ended_failed_logs(
        &self,
        repo: &str,
        commit: &CommitSha,
    ) -> Result<Vec<FailedLog>, PortError> {
        self.job_logs(repo, commit, false)
    }

    fn open_issues(&self, repo: &str) -> Result<Vec<Issue>, PortError> {
        self.issues(repo, "open")
    }

    fn closed_issues(&self, repo: &str) -> Result<Vec<Issue>, PortError> {
        self.issues(repo, "closed")
    }

    fn issues_since(&self, repo: &str, since: Option<&str>) -> Result<Vec<PolledIssue>, PortError> {
        let mut pairs = vec![("state", "all"), ("sort", "created"), ("direction", "asc")];
        // Creation order does not move an issue when it is updated between
        // pages. The poll sorts the collected issues by update time.
        // GitHub's times have whole seconds, and its `since` may leave out
        // an issue changed in the second it names: ask from one second
        // earlier. The poll takes an issue it has seen again as no change.
        let earlier = since.map(|since| stamp_before(since, 1).unwrap_or(since.to_string()));
        if let Some(since) = &earlier {
            pairs.push(("since", since));
        }
        self.list_issues(repo, &pairs, "list the issues changed since the last poll")
    }

    fn own_login(&self, repo: &str) -> Result<String, PortError> {
        self.login(App::Agents, repo)
    }

    fn polled_issue(&self, repo: &str, issue: IssueNumber) -> Result<PolledIssue, PortError> {
        let what = format!("read #{issue}");
        let read: ListedIssue = self
            .call(
                App::Agents,
                repo,
                "GET",
                "/repos/{owner}/{repo}/issues/{issue_number}",
                &format!("/repos/{repo}/issues/{issue}"),
                None,
            )?
            .expect_ok(&what)?
            .json(&what)?;
        Ok(read.polled())
    }

    fn set_milestones_closed(
        &self,
        repo: &str,
        closed: &std::collections::BTreeMap<String, bool>,
    ) -> Result<std::collections::BTreeSet<String>, PortError> {
        self.close_milestones(repo, closed)
    }

    fn create_issue(&self, issue: &NewIssue) -> Result<IssueNumber, PortError> {
        #[derive(Deserialize)]
        struct Created {
            number: i64,
        }
        let repo = &issue.repo;
        let mut body = json!({ "title": issue.title, "body": issue.body, "labels": issue.labels });
        if let Some(title) = &issue.milestone {
            body["milestone"] = json!(self.milestone_number(repo, title)?);
        }
        let what = format!("file an issue titled {:?}", issue.title);
        let created: Created = self
            .call(
                App::Agents,
                repo,
                "POST",
                "/repos/{owner}/{repo}/issues",
                &format!("/repos/{repo}/issues"),
                Some(&body),
            )?
            .expect_ok(&what)?
            .json(&what)?;
        Ok(IssueNumber(created.number))
    }

    /// One PATCH for the title, body and milestone, one POST for the labels
    /// added, and one DELETE per label removed; a 404 on a DELETE is a label
    /// the issue lacks.
    fn write_issue(
        &self,
        repo: &str,
        issue: IssueNumber,
        write: &IssueWrite,
    ) -> Result<(), PortError> {
        let mut patch = serde_json::Map::new();
        if let Some(title) = &write.title {
            patch.insert("title".into(), json!(title));
        }
        if let Some(body) = &write.body {
            patch.insert("body".into(), json!(body));
        }
        if let Some(milestone) = &write.milestone {
            let number = match milestone {
                Some(title) => json!(self.milestone_number(repo, title)?),
                None => Value::Null,
            };
            patch.insert("milestone".into(), number);
        }
        if !patch.is_empty() {
            self.call(
                App::Agents,
                repo,
                "PATCH",
                "/repos/{owner}/{repo}/issues/{issue_number}",
                &format!("/repos/{repo}/issues/{issue}"),
                Some(&Value::Object(patch)),
            )?
            .expect_ok(&format!("write #{issue}"))?;
        }
        if !write.add_labels.is_empty() {
            self.call(
                App::Agents,
                repo,
                "POST",
                "/repos/{owner}/{repo}/issues/{issue_number}/labels",
                &format!("/repos/{repo}/issues/{issue}/labels"),
                Some(&json!({ "labels": write.add_labels })),
            )?
            .expect_ok(&format!("add labels to #{issue}"))?;
        }
        for label in &write.remove_labels {
            let answer = self.call(
                App::Agents,
                repo,
                "DELETE",
                "/repos/{owner}/{repo}/issues/{issue_number}/labels/{name}",
                &format!("/repos/{repo}/issues/{issue}/labels/{}", path_part(label)),
                None,
            )?;
            if answer.status != 404 {
                answer.expect_ok(&format!("remove the label {label:?} from #{issue}"))?;
            }
        }
        Ok(())
    }

    fn issue_comments(
        &self,
        repo: &str,
        issue: IssueNumber,
    ) -> Result<Vec<IssueComment>, PortError> {
        let listed: Vec<ListedComment> = self.every_page(
            repo,
            "/repos/{owner}/{repo}/issues/{issue_number}/comments",
            &format!("/repos/{repo}/issues/{issue}/comments"),
            &format!("read the comments on #{issue}"),
            |page: Vec<ListedComment>| page,
        )?;
        Ok(listed.into_iter().map(ListedComment::comment).collect())
    }

    /// Read with `as_repo`'s token, which reads public repos. A 410 reads as
    /// closed and a 404 is an error, as in `issue_state`.
    fn external_issue(
        &self,
        as_repo: &str,
        repo: &str,
        number: IssueNumber,
    ) -> Result<ExternalIssue, PortError> {
        #[derive(Deserialize)]
        struct Pull {
            merged_at: Option<String>,
        }
        #[derive(Deserialize)]
        struct Read {
            state: String,
            pull_request: Option<Pull>,
        }
        let what = format!("read {repo}#{number}");
        let answer = self.call(
            App::Agents,
            as_repo,
            "GET",
            "/repos/{owner}/{repo}/issues/{issue_number}",
            &format!("/repos/{repo}/issues/{number}"),
            None,
        )?;
        if answer.status == 410 {
            return Ok(ExternalIssue {
                state: ExternalState::Closed,
                newest_comment: None,
            });
        }
        let read: Read = answer.expect_ok(&what)?.json(&what)?;
        let state = match read.state.as_str() {
            "open" => ExternalState::Open,
            _ if read.pull_request.is_some_and(|pr| pr.merged_at.is_some()) => {
                ExternalState::Merged
            }
            _ => ExternalState::Closed,
        };
        let listed: Vec<ListedComment> = self.every_page(
            as_repo,
            "/repos/{owner}/{repo}/issues/{issue_number}/comments",
            &format!("/repos/{repo}/issues/{number}/comments"),
            &format!("read the comments on {repo}#{number}"),
            |page: Vec<ListedComment>| page,
        )?;
        Ok(ExternalIssue {
            state,
            newest_comment: listed
                .into_iter()
                .map(ListedComment::comment)
                .max_by_key(|comment| comment.created_at),
        })
    }

    fn repo_comments(
        &self,
        repo: &str,
        instead_of: usize,
    ) -> Result<Option<Vec<(IssueNumber, IssueComment)>>, PortError> {
        self.comments_by_update(repo, instead_of)
    }

    /// A 410 (deleted) reads as closed. A 404 is an error, not a close: GitHub
    /// also answers 404 for an issue the App cannot read, and a hold or an
    /// import must not read that as the issue having ended.
    fn issue_state(&self, repo: &str, issue: IssueNumber) -> Result<IssueState, PortError> {
        #[derive(Deserialize)]
        struct State {
            state: String,
        }
        let what = format!("read the state of #{issue}");
        let answer = self.call(
            App::Agents,
            repo,
            "GET",
            "/repos/{owner}/{repo}/issues/{issue_number}",
            &format!("/repos/{repo}/issues/{issue}"),
            None,
        )?;
        if answer.status == 410 {
            return Ok(IssueState::Closed);
        }
        if answer.status == 404 {
            return Err(PortError::Failed {
                port: "github",
                message: format!(
                    "{what}: GitHub answered 404, so the issue does not exist or the App \
                     cannot read it"
                ),
            });
        }
        let read: State = answer.expect_ok(&what)?.json(&what)?;
        Ok(match read.state.as_str() {
            "open" => IssueState::Open,
            _ => IssueState::Closed,
        })
    }

    fn issue_labels(&self, repo: &str, issue: IssueNumber) -> Result<Vec<String>, PortError> {
        #[derive(Deserialize)]
        struct Read {
            labels: Vec<ListedName>,
        }
        let what = format!("read the labels of #{issue}");
        let read: Read = self
            .call(
                App::Agents,
                repo,
                "GET",
                "/repos/{owner}/{repo}/issues/{issue_number}",
                &format!("/repos/{repo}/issues/{issue}"),
                None,
            )?
            .expect_ok(&what)?
            .json(&what)?;
        Ok(read.labels.into_iter().map(|label| label.name).collect())
    }

    fn reopen_issue(&self, repo: &str, issue: IssueNumber) -> Result<(), PortError> {
        self.call(
            App::Agents,
            repo,
            "PATCH",
            "/repos/{owner}/{repo}/issues/{issue_number}",
            &format!("/repos/{repo}/issues/{issue}"),
            Some(&json!({ "state": "open" })),
        )?
        .expect_ok(&format!("reopen #{issue}"))?;
        Ok(())
    }

    /// The base branch's workflow runs that finished at or after `since`,
    /// every page; those that finished `success` or `failure` are counted
    /// once a commit. GitHub filters only on creation, and a run finishes at
    /// most [`LONGEST_RUN_MS`] after it was created, so the listing starts
    /// that far before `since` and each run's `updated_at` is compared with
    /// `since` itself.
    fn base_runs_since(&self, repo: &str, since: Timestamp) -> Result<u32, PortError> {
        let branch = &self.config.base_branch;
        let from = Timestamp(since.0.saturating_sub(LONGEST_RUN_MS));
        let created = format!(">={}", crate::store::format_stamp(from));
        let runs = self.every_page(
            repo,
            "/repos/{owner}/{repo}/actions/runs",
            &format!(
                "/repos/{repo}/actions/runs?{}",
                query(&[("branch", branch), ("created", &created)])
            ),
            &format!("list the CI runs on {branch}"),
            |runs: BaseRuns| runs.workflow_runs,
        )?;
        Ok(commits_finished_since(&runs, since))
    }

    fn main_reading(&self, repo: &str) -> super::super::MainReading {
        let _reading = reading("main_reading");
        self.read_main_reading(repo)
    }

    fn base_ci(&self, repo: &str) -> Result<BaseCi, PortError> {
        let _reading = reading("base_ci");
        self.read_base_ci(repo)
    }

    fn base_finished_run(
        &self,
        repo: &str,
    ) -> Result<Vec<crate::ports::github::FinishedMainRun>, PortError> {
        self.read_base_finished_run(repo)
    }

    fn last_finished_run(
        &self,
        repo: &str,
    ) -> Result<Option<Vec<crate::ports::github::FinishedMainRun>>, PortError> {
        Ok(self.read_last_finished_run(repo))
    }

    fn base_failed(&self, repo: &str) -> Result<Vec<Check>, PortError> {
        self.read_base_failed(repo)
    }

    fn base_commits(&self, repo: &str, n: usize) -> Result<Vec<CommitSha>, PortError> {
        self.read_base_commits(repo, n)
    }

    fn base_commits_from(
        &self,
        repo: &str,
        commit: &str,
    ) -> Result<Option<Vec<CommitSha>>, PortError> {
        self.read_base_commits_from(repo, commit)
    }

    fn commit_ci(&self, repo: &str, commit: &str) -> Result<super::super::CommitCi, PortError> {
        self.read_commit_ci(repo, commit)
    }

    fn commit_main_state(
        &self,
        repo: &str,
        commit: &str,
        counted: &[String],
    ) -> Result<BaseCi, PortError> {
        self.read_commit_main_state(repo, commit, counted)
    }

    fn commit_check_passed(&self, repo: &str, commit: &str, name: &str) -> Result<bool, PortError> {
        self.read_commit_check_passed(repo, commit, name)
    }

    fn commit_passed(
        &self,
        repo: &str,
        commit: &str,
        counted: &[String],
    ) -> Result<bool, PortError> {
        self.read_commit_passed(repo, commit, counted)
    }

    fn commit_failed(&self, repo: &str, commit: &str) -> Result<Vec<Check>, PortError> {
        self.read_commit_failed(repo, commit)
    }

    /// The base branch's head, from its combined status, which names the
    /// commit it was read on.
    fn merged_pr(
        &self,
        repo: &str,
        commit: &CommitSha,
        pr: Option<PrNumber>,
    ) -> Result<Option<crate::ports::github::PrText>, PortError> {
        let _reading = reading("merged_pr");
        #[derive(Deserialize)]
        struct Text {
            #[serde(default)]
            title: String,
            #[serde(default)]
            body: Option<String>,
            #[serde(default)]
            merged_at: Option<String>,
        }
        let text = |pull: Text| crate::ports::github::PrText {
            title: pull.title,
            body: pull.body.unwrap_or_default(),
        };
        let what = format!("read the PR that made {commit}");
        let Some(pr) = pr else {
            let pulls: Vec<Text> = self
                .call(
                    App::Agents,
                    repo,
                    "GET",
                    "/repos/{owner}/{repo}/commits/{commit_sha}/pulls",
                    &format!("/repos/{repo}/commits/{commit}/pulls"),
                    None,
                )?
                .expect_ok(&what)?
                .json(&what)?;
            return Ok(pulls
                .into_iter()
                .find(|pull| pull.merged_at.is_some())
                .map(text));
        };
        let pull: Text = self
            .call(
                App::Agents,
                repo,
                "GET",
                "/repos/{owner}/{repo}/pulls/{pull_number}",
                &format!("/repos/{repo}/pulls/{pr}"),
                None,
            )?
            .expect_ok(&what)?
            .json(&what)?;
        Ok(Some(text(pull)))
    }

    /// `allow_auto_merge` from the repo's settings; a read that does not
    /// carry it is an error, never taken as off.
    fn allows_auto_merge(&self, repo: &str) -> Result<bool, PortError> {
        #[derive(Deserialize)]
        struct Settings {
            allow_auto_merge: Option<bool>,
        }
        let what = format!("read whether {repo} allows auto-merge");
        let settings: Settings = self
            .call(
                App::Agents,
                repo,
                "GET",
                "/repos/{owner}/{repo}",
                &format!("/repos/{repo}"),
                None,
            )?
            .expect_ok(&what)?
            .json(&what)?;
        settings.allow_auto_merge.ok_or_else(|| PortError::Failed {
            port: "github",
            message: format!("{what}: GitHub's answer does not say"),
        })
    }

    fn base_head(&self, repo: &str) -> Result<Option<CommitSha>, PortError> {
        #[derive(Deserialize)]
        struct Head {
            sha: String,
        }
        let reference = &self.config.base_branch;
        let what = format!("read the head of {reference}");
        let head: Head = self
            .call(
                App::Agents,
                repo,
                "GET",
                "/repos/{owner}/{repo}/commits/{ref}/status",
                &format!(
                    "/repos/{repo}/commits/{reference}/status?{}",
                    query(&[("per_page", "1")])
                ),
                None,
            )?
            .expect_ok(&what)?
            .json(&what)?;
        Ok(Some(CommitSha(head.sha)))
    }

    fn pending_runs(&self, repo: &str, reference: &str) -> Result<Vec<Check>, PortError> {
        let checks = self.read_checks(repo, reference, true)?;
        Ok(checks
            .into_iter()
            .filter(|check| check.state == CheckState::Pending)
            .collect())
    }

    fn active_runs(&self, repo: &str) -> Result<Vec<super::super::ActiveRun>, PortError> {
        self.in_progress_runs(repo)
    }

    fn cancel_run(&self, repo: &str, run: RunAttempt) -> Result<RunAttempt, PortError> {
        self.cancel_current_attempt(repo, run)
    }

    fn rerun_run(&self, repo: &str, run: RunAttempt) -> Result<(), PortError> {
        let _moved = self.cache.state.main_state.forget_after(repo);
        self.act_on_run(repo, run, "rerun")
    }

    fn workflow_runs(
        &self,
        repo: &str,
        workflow: &str,
        branch: &str,
    ) -> Result<Vec<super::super::WorkflowRun>, PortError> {
        let _reading = reading("workflow_runs");
        #[derive(Deserialize)]
        struct Runs {
            workflow_runs: Vec<ListedRun>,
        }
        let what = format!("list the runs of {workflow} on {branch}");
        // One page: the hold goes back at most `WORKFLOW_RUNS` runs.
        let runs: Runs = self
            .call(
                App::Agents,
                repo,
                "GET",
                "/repos/{owner}/{repo}/actions/workflows/{workflow_id}/runs",
                &format!(
                    "/repos/{repo}/actions/workflows/{}/runs?{}",
                    path_part(workflow),
                    query(&[
                        ("branch", branch),
                        ("per_page", &super::super::WORKFLOW_RUNS.to_string()),
                    ])
                ),
                None,
            )?
            .expect_ok(&what)?
            .json(&what)?;
        runs.workflow_runs
            .into_iter()
            .map(|run| run.read(&what))
            .collect()
    }

    fn releases(&self, repo: &str) -> Result<Vec<super::super::Release>, PortError> {
        #[derive(Deserialize)]
        struct Listed {
            tag_name: String,
            draft: bool,
            prerelease: bool,
            published_at: Option<String>,
        }
        #[derive(Deserialize)]
        struct Tag {
            name: String,
            commit: Tagged,
        }
        #[derive(Deserialize)]
        struct Tagged {
            sha: String,
        }
        let listed = self.every_page(
            repo,
            "/repos/{owner}/{repo}/releases",
            &format!("/repos/{repo}/releases"),
            "list the releases",
            |page: Vec<Listed>| page,
        )?;
        if listed.is_empty() {
            return Ok(Vec::new());
        }
        let tags = self.every_page(
            repo,
            "/repos/{owner}/{repo}/tags",
            &format!("/repos/{repo}/tags"),
            "list the tags",
            |page: Vec<Tag>| page,
        )?;
        let tags: std::collections::HashMap<String, String> = tags
            .into_iter()
            .map(|tag| (tag.name, tag.commit.sha))
            .collect();
        // A release whose tag was deleted holds no commit: it is left out.
        let releases = listed.into_iter().filter(|release| !release.draft);
        Ok(releases
            .filter_map(|release| {
                let at = release.published_at.as_deref();
                Some(super::super::Release {
                    published_at: at.and_then(crate::store::parse_stamp),
                    sha: tags.get(&release.tag_name)?.clone(),
                    tag: release.tag_name,
                    prerelease: release.prerelease,
                })
            })
            .collect())
    }

    fn commit_contains(&self, repo: &str, head: &str, commit: &str) -> Result<bool, PortError> {
        #[derive(Deserialize)]
        struct Compared {
            status: String,
        }
        let what = format!("compare {commit} with {head}");
        let compared: Compared = self
            .call(
                App::Agents,
                repo,
                "GET",
                "/repos/{owner}/{repo}/compare/{basehead}",
                &format!(
                    "/repos/{repo}/compare/{}...{}?per_page=1",
                    path_part(commit),
                    path_part(head)
                ),
                None,
            )?
            .expect_ok(&what)?
            .json(&what)?;
        Ok(matches!(compared.status.as_str(), "ahead" | "identical"))
    }

    fn workflow_run(
        &self,
        repo: &str,
        run: i64,
    ) -> Result<Option<super::super::WorkflowRun>, PortError> {
        let _reading = reading("workflow_run");
        let what = format!("read run {run}");
        let answer = self.call(
            App::Agents,
            repo,
            "GET",
            "/repos/{owner}/{repo}/actions/runs/{run_id}",
            &format!("/repos/{repo}/actions/runs/{run}"),
            None,
        )?;
        if answer.status == 404 {
            return Ok(None);
        }
        let listed: ListedRun = answer.expect_ok(&what)?.json(&what)?;
        listed.read(&what).map(Some)
    }

    fn run_jobs(
        &self,
        repo: &str,
        run: RunAttempt,
    ) -> Result<Vec<super::super::RunJob>, PortError> {
        let _reading = reading("run_jobs");
        Ok(self
            .jobs(repo, run.run, run.attempt)?
            .into_iter()
            .map(|job| {
                let seconds = match (
                    job.started_at
                        .as_deref()
                        .and_then(crate::store::parse_stamp),
                    job.completed_at
                        .as_deref()
                        .and_then(crate::store::parse_stamp),
                ) {
                    (Some(start), Some(end)) => {
                        (end.0.saturating_sub(start.0).max(0) / 1000) as u64
                    }
                    _ => 0,
                };
                super::super::RunJob {
                    name: job.name,
                    conclusion: job.conclusion,
                    seconds,
                }
            })
            .collect())
    }

    fn commit_runs(
        &self,
        repo: &str,
        commit: &str,
    ) -> Result<Vec<super::super::CommitRun>, PortError> {
        let _reading = reading("commit_runs");
        self.list_commit_runs(repo, commit)
    }

    fn open_prs(&self, repo: &str, base: &str) -> Result<Vec<super::super::OpenPull>, PortError> {
        let _reading = reading("open_prs");
        self.list_open_prs(repo, base)
    }

    fn run_artifact(
        &self,
        repo: &str,
        run: crate::ports::github::RunAttempt,
        name: &str,
    ) -> Result<Option<super::super::ArtifactFiles>, PortError> {
        self.read_artifact(repo, run, name)
    }

    fn post_ci_status(
        &self,
        repo: &str,
        commit: &CommitSha,
        state: &str,
        description: &str,
    ) -> Result<(), PortError> {
        self.post_verdict(repo, commit, state, description)
    }

    fn set_ticket(&self, ticket: Option<TicketId>) {
        self.ticket.set(ticket);
    }

    fn held_tokens(&self) -> Vec<String> {
        self.cache.held(self.clock.now())
    }
}

/// Whether a 403's `message` is GitHub refusing a change to a workflow file
/// for want of the `workflows` permission: "refusing to allow a GitHub App to
/// create or update workflow `<path>` without `workflows` permission".
fn refuses_workflow(message: &str) -> bool {
    let message = message.to_lowercase();
    message.contains("create or update workflow")
        && message.contains("without `workflows` permission")
}
