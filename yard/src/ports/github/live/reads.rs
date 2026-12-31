//! Building the adapter, and the reads its port methods share.

use super::*;

/// A milestone as GitHub lists it.
#[derive(Deserialize)]
struct Milestone {
    number: i64,
    title: String,
    state: Option<String>,
}

/// Extract only the canonical URL for this repo and check's job.
fn actions_run_id(url: &str, repo: &str, job: i64) -> Option<i64> {
    let rest = url.strip_prefix(&format!("https://github.com/{repo}/actions/runs/"))?;
    let (run, url_job) = rest.split_once("/job/")?;
    if run.is_empty() || !run.bytes().all(|c| c.is_ascii_digit()) || url_job != job.to_string() {
        return None;
    }
    run.parse::<i64>().ok().filter(|id| *id > 0)
}

impl LiveGitHub {
    pub(crate) fn new(config: LiveConfig, clock: Arc<dyn Clock>, log: CallLog) -> LiveGitHub {
        let http = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(REQUEST_TIMEOUT))
            .user_agent("yard")
            .build()
            .into();
        let gated_http = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(GATED_REQUEST_TIMEOUT))
            .user_agent("yard")
            .build()
            .into();
        LiveGitHub {
            config,
            http,
            gated_http,
            gated: Cell::new(None),
            within: Cell::new(None),
            clock,
            log,
            log_failed: Cell::new(false),
            log_error: RefCell::new(None),
            warn: Box::new(|message| eprintln!("{message}")),
            sleep: Box::new(std::thread::sleep),
            ticket: Cell::new(None),
            watch: RefCell::new(None),
            actor: None,
            cache: TokenCache::default(),
            patterns: HashMap::new(),
        }
    }

    /// Read the failed jobs' logs of each repo of `patterns` with its
    /// `failed_test_pattern`, as its local check is read.
    pub(crate) fn with_failed_test_patterns(
        mut self,
        patterns: HashMap<String, FailedTestPattern>,
    ) -> LiveGitHub {
        self.patterns = patterns;
        self
    }

    /// Keep installations and tokens in `cache`, which other instances share.
    pub(crate) fn with_cache(mut self, cache: TokenCache) -> LiveGitHub {
        self.cache = cache;
        self
    }

    /// The caches, for one lookup or update: never held across a request.
    pub(super) fn caches(&self) -> MutexGuard<'_, Caches> {
        self.cache
            .state
            .caches
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Replace how a rate-limit wait is slept, so a test need not wait.
    #[cfg(test)]
    pub(crate) fn with_sleep(mut self, sleep: Box<dyn Fn(Duration)>) -> LiveGitHub {
        self.sleep = sleep;
        self
    }

    /// Log every call as made for `actor`: the caller of `yard gh-token`.
    pub(crate) fn with_actor(mut self, actor: String) -> LiveGitHub {
        self.actor = Some(actor);
        self
    }

    /// Replace where the call-log warning goes, so a test can read it.
    #[cfg(test)]
    pub(crate) fn with_warn(mut self, warn: Box<dyn Fn(&str)>) -> LiveGitHub {
        self.warn = warn;
        self
    }

    /// The check runs and the commit statuses on `reference`, a commit or a
    /// branch: two calls, plus one for each further page of 100, plus one for
    /// each failed Actions check, to learn its run, attempt and platform.
    pub(super) fn checks(&self, repo: &str, reference: &str) -> Result<Vec<Check>, PortError> {
        self.read_checks(repo, reference, false)
    }

    /// [`Self::checks`], and with `pending` also one call for each
    /// unfinished Actions check, for the run and platform an alert names.
    pub(super) fn read_checks(
        &self,
        repo: &str,
        reference: &str,
        pending: bool,
    ) -> Result<Vec<Check>, PortError> {
        let what = format!("read the checks on {reference}");
        let mut runs = Vec::new();
        for page in 1.. {
            let read: CheckRuns = self
                .call(
                    App::Agents,
                    repo,
                    "GET",
                    "/repos/{owner}/{repo}/commits/{ref}/check-runs",
                    &format!(
                        "/repos/{repo}/commits/{reference}/check-runs?{}",
                        query(&[("per_page", &PAGE.to_string()), ("page", &page.to_string())])
                    ),
                    None,
                )?
                .expect_ok(&what)?
                .json(&what)?;
            let last = read.check_runs.len() < PAGE;
            runs.extend(read.check_runs);
            if last {
                break;
            }
        }
        let what = format!("read the statuses on {reference}");
        let mut statuses = Vec::new();
        for page in 1.. {
            let read: CombinedStatus = self
                .call(
                    App::Agents,
                    repo,
                    "GET",
                    "/repos/{owner}/{repo}/commits/{ref}/status",
                    &format!(
                        "/repos/{repo}/commits/{reference}/status?{}",
                        query(&[("per_page", &PAGE.to_string()), ("page", &page.to_string())])
                    ),
                    None,
                )?
                .expect_ok(&what)?
                .json(&what)?;
            let last = read.statuses.len() < PAGE;
            statuses.extend(read.statuses);
            if last {
                break;
            }
        }
        let mut checks = Vec::new();
        let mut finished_runs: HashMap<i64, Option<String>> = HashMap::new();
        for run in &runs {
            let mut state = run.state();
            let mut conclusion = run.conclusion.clone();
            let actions = run.app.as_ref().is_some_and(|app| app.slug == ACTIONS);
            let url_run = (state == CheckState::Pending && actions && !pending)
                .then(|| {
                    run.details_url
                        .as_deref()
                        .and_then(|url| actions_run_id(url, repo, run.id))
                })
                .flatten();
            let (mut run_attempt, mut platform) = match state {
                CheckState::Failed if actions => self.job_run(repo, run.id)?,
                CheckState::Pending if actions && url_run.is_none() => {
                    self.job_run(repo, run.id)?
                }
                _ => (None, None),
            };
            // A job of a finished run has finished, whatever its own status
            // says: it fails unless its run's conclusion passed it.
            if state == CheckState::Pending
                && let Some(run_id) = url_run.or_else(|| run_attempt.as_ref().map(|a| a.run))
            {
                let conclusion_of_run = match finished_runs.get(&run_id) {
                    Some(known) => known.clone(),
                    None => {
                        let read = self.run_conclusion(repo, run_id)?;
                        finished_runs.insert(run_id, read.clone());
                        read
                    }
                };
                if let Some(ended) = conclusion_of_run {
                    state = if matches!(ended.as_str(), "success" | "neutral" | "skipped") {
                        CheckState::Passed
                    } else {
                        CheckState::Failed
                    };
                    // A newly failed check needs its attempt and platform for
                    // the same downstream handling as an already failed job.
                    if state == CheckState::Failed && url_run.is_some() {
                        (run_attempt, platform) = self.job_run(repo, run.id)?;
                    }
                    // The verdict came from the run: carry how it ended.
                    conclusion = Some(ended);
                }
            }
            let (run_attempt, platform) = if state == CheckState::Pending && !pending {
                (None, None)
            } else {
                (run_attempt, platform)
            };
            checks.push(Check {
                name: run.name.clone(),
                state,
                run: run_attempt,
                queued: run.queued(),
                platform,
                conclusion,
            });
        }
        let statuses = statuses.iter().map(|status| Check {
            name: status.context.clone(),
            state: status.state(),
            run: None,
            queued: false,
            platform: None,
            // A status is no check run: it never proves a fix.
            conclusion: None,
        });
        Ok(checks.into_iter().chain(statuses).collect())
    }

    /// The conclusion of Actions run `id`, or `None` while the run has not
    /// finished. A finished run with no conclusion reads `cancelled`.
    fn run_conclusion(&self, repo: &str, id: i64) -> Result<Option<String>, PortError> {
        let what = format!("read Actions run {id}");
        let run: CiRun = self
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
        Ok(finished(&run.status, run.conclusion.as_deref())
            .then(|| run.conclusion.unwrap_or_else(|| "cancelled".to_string())))
    }

    /// The run and attempt of the Actions job behind check run `id`, and the
    /// platform its runner labels name: an Actions check run's id is its
    /// job's id. `None` when GitHub has no such job.
    pub(super) fn job_run(
        &self,
        repo: &str,
        id: i64,
    ) -> Result<(Option<RunAttempt>, Option<String>), PortError> {
        #[derive(Deserialize)]
        struct JobRun {
            run_id: i64,
            run_attempt: u32,
            #[serde(default)]
            labels: Vec<String>,
        }
        let key = (repo.to_string(), id);
        if let Some((run, platform)) = self.caches().jobs.get(&key).cloned() {
            return Ok((Some(run), platform));
        }
        let what = format!("read Actions job {id}");
        let answer = self.call(
            App::Agents,
            repo,
            "GET",
            "/repos/{owner}/{repo}/actions/jobs/{job_id}",
            &format!("/repos/{repo}/actions/jobs/{id}"),
            None,
        )?;
        if answer.status == 404 {
            return Ok((None, None));
        }
        let job: JobRun = answer.expect_ok(&what)?.json(&what)?;
        let platform = (!job.labels.is_empty()).then(|| job.labels.join("/"));
        let run = RunAttempt {
            run: job.run_id,
            attempt: job.run_attempt,
        };
        let mut caches = self.caches();
        // Bound memory even on long-running installations. Eviction only
        // causes another read; it cannot change the answer.
        if caches.jobs.len() >= 10_000
            && let Some(oldest) = caches.jobs.keys().next().cloned()
        {
            caches.jobs.remove(&oldest);
        }
        caches.jobs.insert(key, (run, platform.clone()));
        Ok((Some(run), platform))
    }

    /// Every page of the repo's issues in `state` (`open` or `closed`),
    /// oldest first; GitHub lists pull requests as issues too, and those are
    /// left out.
    pub(super) fn issues(&self, repo: &str, state: &str) -> Result<Vec<Issue>, PortError> {
        let pairs = [("state", state), ("sort", "created"), ("direction", "asc")];
        let mut issues: Vec<Issue> = self
            .list_issues(repo, &pairs, &format!("list the {state} issues"))?
            .into_iter()
            .map(|polled| polled.issue)
            .collect();
        issues.sort_by_key(|issue| issue.number);
        Ok(issues)
    }

    /// Every page of the repo's issues the query `pairs` lists, in the order
    /// GitHub gives them, pull requests left out.
    pub(super) fn list_issues(
        &self,
        repo: &str,
        pairs: &[(&str, &str)],
        what: &str,
    ) -> Result<Vec<PolledIssue>, PortError> {
        let listed: Vec<ListedIssue> = self.every_page(
            repo,
            "/repos/{owner}/{repo}/issues",
            &format!("/repos/{repo}/issues?{}", query(pairs)),
            what,
            |page: Vec<ListedIssue>| page,
        )?;
        Ok(listed
            .into_iter()
            .filter(|issue| issue.pull_request.is_none())
            .map(ListedIssue::polled)
            .collect())
    }

    /// [`GitHub::repo_comments`]: the repo-wide list in order of update.
    ///
    /// GitHub refuses page 301 of it, and a comment edited or deleted while
    /// the list is read shifts every later one to an earlier place, past a
    /// page already counted. So each request asks `since` the last time
    /// seen, not for the next page number. Page numbers are used only where
    /// a full page does not reach a later second, and those pages are read
    /// again until a pass finds nothing new. A second that fills every page
    /// GitHub gives cannot be read past, so the answer is then `None`, and
    /// the caller asks issue by issue.
    pub(super) fn comments_by_update(
        &self,
        repo: &str,
        instead_of: usize,
    ) -> Result<Option<Vec<(IssueNumber, IssueComment)>>, PortError> {
        let what = "read the repo's issue comments";
        // By URL, so a comment read twice is kept once, as last read.
        let mut found: HashMap<String, (u64, IssueNumber, IssueComment)> = HashMap::new();
        let mut since: Option<String> = None;
        let (mut page, mut added) = (1, false);
        loop {
            let size = PAGE.to_string();
            let number = page.to_string();
            let mut pairs = vec![("sort", "updated"), ("direction", "asc")];
            if let Some(since) = &since {
                pairs.push(("since", since));
            }
            pairs.extend([("per_page", size.as_str()), ("page", number.as_str())]);
            let answer = self
                .call(
                    App::Agents,
                    repo,
                    "GET",
                    "/repos/{owner}/{repo}/issues/comments",
                    &format!("/repos/{repo}/issues/comments?{}", query(&pairs)),
                    None,
                )?
                .expect_ok(what)?;
            if found.is_empty() && answer.last_page.is_some_and(|last| last > instead_of) {
                return Ok(None);
            }
            let read: Vec<ListedComment> = answer.json(what)?;
            let full = read.len() == PAGE;
            let later = read
                .last()
                .filter(|_| full)
                .and_then(|last| stamp_before(&last.updated_at, 1))
                // Stamps of one form sort as their times do.
                .filter(|later| since.as_ref().is_none_or(|since| later > since));
            for comment in read {
                let issue = comment
                    .issue_url
                    .rsplit('/')
                    .next()
                    .and_then(|number| number.parse().ok())
                    .ok_or_else(|| PortError::Failed {
                        port: "github",
                        message: format!("{what}: {} names no issue", comment.html_url),
                    })?;
                let url = comment.html_url.clone();
                let entry = (comment.id, IssueNumber(issue), comment.comment());
                added |= found.insert(url, entry).is_none();
            }
            if full && later.is_none() {
                if page == LAST_COMMENTS_PAGE {
                    return Ok(None);
                }
                page += 1;
                continue;
            }
            if page > 1 && added {
                (page, added) = (1, false);
                continue;
            }
            if later.is_none() {
                break;
            }
            (since, page, added) = (later, 1, false);
        }
        let mut found: Vec<_> = found.into_values().collect();
        // By id, as one issue's own list is.
        found.sort_by(|a, b| (a.0, &a.2.url).cmp(&(b.0, &b.2.url)));
        Ok(Some(
            found
                .into_iter()
                .map(|(_, issue, comment)| (issue, comment))
                .collect(),
        ))
    }

    /// The repo's milestones, open and closed.
    fn milestones(&self, repo: &str) -> Result<Vec<Milestone>, PortError> {
        self.every_page(
            repo,
            "/repos/{owner}/{repo}/milestones",
            &format!("/repos/{repo}/milestones?{}", query(&[("state", "all")])),
            "list the milestones",
            |page: Vec<Milestone>| page,
        )
    }

    /// [`GitHub::set_milestones_closed`]: one list, then one PATCH for each
    /// milestone whose state differs.
    pub(super) fn close_milestones(
        &self,
        repo: &str,
        closed: &std::collections::BTreeMap<String, bool>,
    ) -> Result<std::collections::BTreeSet<String>, PortError> {
        let mut had = std::collections::BTreeSet::new();
        for found in self.milestones(repo)? {
            let Some(&close) = closed.get(&found.title) else {
                continue;
            };
            had.insert(found.title.clone());
            let state = if close { "closed" } else { "open" };
            if found.state.as_deref() == Some(state) {
                continue;
            }
            let number = found.number;
            self.call(
                App::Agents,
                repo,
                "PATCH",
                "/repos/{owner}/{repo}/milestones/{milestone_number}",
                &format!("/repos/{repo}/milestones/{number}"),
                Some(&json!({ "state": state })),
            )?
            .expect_ok(&format!("set the milestone {:?} {state}", found.title))?;
        }
        Ok(had)
    }

    /// The number of the repo's milestone titled `title`, open or closed;
    /// made when there is none.
    pub(super) fn milestone_number(&self, repo: &str, title: &str) -> Result<i64, PortError> {
        let listed = self.milestones(repo)?;
        if let Some(found) = listed.into_iter().find(|listed| listed.title == title) {
            return Ok(found.number);
        }
        let what = format!("make the milestone {title:?}");
        let made: Milestone = self
            .call(
                App::Agents,
                repo,
                "POST",
                "/repos/{owner}/{repo}/milestones",
                &format!("/repos/{repo}/milestones"),
                Some(&json!({ "title": title })),
            )?
            .expect_ok(&what)?
            .json(&what)?;
        Ok(made.number)
    }

    /// The head of `branch` on the remote, read with the agents App's own
    /// token: `None` when the branch is not there.
    pub(crate) fn branch_head(
        &self,
        repo: &str,
        branch: &str,
    ) -> Result<Option<CommitSha>, PortError> {
        #[derive(Deserialize)]
        struct Object {
            sha: String,
        }
        #[derive(Deserialize)]
        struct Ref {
            object: Object,
        }
        let what = format!("read the head of {branch}");
        // A full ref (`refs/yard/closed/<ticket>`) is read as it is named.
        let path = match branch.strip_prefix("refs/") {
            Some(full) => full.to_string(),
            None => format!("heads/{branch}"),
        };
        let answer = self.call(
            App::Agents,
            repo,
            "GET",
            "/repos/{owner}/{repo}/git/ref/{ref}",
            &format!("/repos/{repo}/git/ref/{path}"),
            None,
        )?;
        if answer.status == 404 {
            return Ok(None);
        }
        let found: Ref = answer.expect_ok(&what)?.json(&what)?;
        Ok(Some(CommitSha(found.object.sha)))
    }

    /// Every item of a listing, a page of 100 at a time until a short page.
    /// `path` carries the listing's own query, if any.
    pub(super) fn every_page<P: DeserializeOwned, T>(
        &self,
        repo: &str,
        route: &'static str,
        path: &str,
        what: &str,
        items: impl Fn(P) -> Vec<T>,
    ) -> Result<Vec<T>, PortError> {
        let join = if path.contains('?') { '&' } else { '?' };
        let mut all = Vec::new();
        for page in 1.. {
            let paging = query(&[("per_page", &PAGE.to_string()), ("page", &page.to_string())]);
            let read: P = self
                .call(
                    App::Agents,
                    repo,
                    "GET",
                    route,
                    &format!("{path}{join}{paging}"),
                    None,
                )?
                .expect_ok(what)?
                .json(what)?;
            let read = items(read);
            let last = read.len() < PAGE;
            all.extend(read);
            if last {
                break;
            }
        }
        Ok(all)
    }

    /// The Actions runs on `commit`, every page.
    pub(super) fn ci_runs(&self, repo: &str, commit: &CommitSha) -> Result<Vec<CiRun>, PortError> {
        #[derive(Deserialize)]
        struct Runs {
            workflow_runs: Vec<CiRun>,
        }
        self.every_page(
            repo,
            "/repos/{owner}/{repo}/actions/runs",
            &format!(
                "/repos/{repo}/actions/runs?{}",
                query(&[("head_sha", &commit.0)])
            ),
            &format!("list the CI runs on {commit}"),
            |runs: Runs| runs.workflow_runs,
        )
    }

    /// Add to `tests` each test the logs of run `run`'s first attempt's
    /// failed jobs name, read with the repo's `failed_test_pattern`. A job
    /// whose log names no test, or cannot be had, is named itself, as
    /// `job:<workflow>/<job>`, so a rerun it passes still sights a flake,
    /// unless it failed only because a job named here did not succeed.
    pub(super) fn first_attempt_tests(
        &self,
        repo: &str,
        run: &CiRun,
        tests: &mut Vec<String>,
    ) -> Result<(), PortError> {
        let mut failed = Vec::new();
        for job in self
            .jobs(repo, run.id, 1)?
            .iter()
            // The first attempt has finished: the run is past it or failed.
            .filter(|job| job.failed(true))
        {
            let (names, log) = self.failed_job_names(repo, run, job)?;
            failed.push((job.name.clone(), names, log));
        }
        let named: Vec<&str> = failed
            .iter()
            .filter(|(_, names, _)| !names.is_empty())
            .map(|(job, _, _)| job.as_str())
            .collect();
        for (job, names, log) in &failed {
            // An aggregate job that only repeats a needed job's failure is
            // no flake of its own.
            let own = format!("job:{}/{job}", run.name);
            if names.as_slice() == [own]
                && super::super::aggregate::only_needed_jobs_failed(log, &named)
            {
                continue;
            }
            for name in names {
                if !tests.contains(name) {
                    tests.push(name.clone());
                }
            }
        }
        Ok(())
    }

    /// What the failed `job` of `run` names: the tests its log does, or
    /// `job:<workflow>/<job>` when it names none or cannot be had, and
    /// nothing when its build failed. With the names, the log, empty when
    /// it cannot be had.
    fn failed_job_names(
        &self,
        repo: &str,
        run: &CiRun,
        job: &Job,
    ) -> Result<(Vec<String>, String), PortError> {
        let log = self.call(
            App::Agents,
            repo,
            "GET",
            "/repos/{owner}/{repo}/actions/jobs/{job_id}/logs",
            &format!("/repos/{repo}/actions/jobs/{}/logs", job.id),
            None,
        )?;
        // A failed build cannot establish that any test in this job is
        // flaky, even if the next attempt passes.
        if log.ok() && crate::ports::job_runner::test_report::build_failed_output(&log.body) {
            return Ok((Vec::new(), log.body));
        }
        let mut names = if log.ok() {
            self.log_tests(repo, &log.body)
        } else {
            Vec::new()
        };
        if names.is_empty() && !job.name.is_empty() {
            names.push(format!("job:{}/{}", run.name, job.name));
        }
        let body = if log.ok() { log.body } else { String::new() };
        Ok((names, body))
    }

    /// [`super::super::GitHub::job_failures`]. An attempt before the run's
    /// latest says how it ended only when asked for itself.
    pub(super) fn every_job_failure(
        &self,
        repo: &str,
        commit: &CommitSha,
    ) -> Result<Vec<JobFailure>, PortError> {
        #[derive(Deserialize)]
        struct Attempt {
            conclusion: Option<String>,
        }
        let mut found = Vec::new();
        for run in self.ci_runs(repo, commit)? {
            for attempt in 1..=run.run_attempt {
                let jobs = self.jobs(repo, run.id, attempt)?;
                let latest = attempt == run.run_attempt;
                let ended = !latest || finished(&run.status, run.conclusion.as_deref());
                let failed: Vec<&Job> = jobs.iter().filter(|job| job.failed(ended)).collect();
                if failed.is_empty() {
                    continue;
                }
                let conclusion = if latest {
                    run.conclusion.clone()
                } else {
                    let what = format!("read attempt {attempt} of CI run {}", run.id);
                    self.call(
                        App::Agents,
                        repo,
                        "GET",
                        "/repos/{owner}/{repo}/actions/runs/{run_id}/attempts/{attempt_number}",
                        &format!("/repos/{repo}/actions/runs/{}/attempts/{attempt}", run.id),
                        None,
                    )?
                    .expect_ok(&what)?
                    .json::<Attempt>(&what)?
                    .conclusion
                };
                let cancelled = conclusion.as_deref() == Some("cancelled");
                for job in failed {
                    found.push(JobFailure {
                        job: format!("{}/{}", run.name, job.name),
                        names: self.failed_job_names(repo, &run, job)?.0,
                        cancelled,
                    });
                }
            }
        }
        Ok(found)
    }

    /// The tests a CI job log names as failed: with `repo`'s
    /// `failed_test_pattern`, else the libtest line. GitHub puts a timestamp
    /// before each line; a pattern is matched against the line without it.
    pub(super) fn log_tests(&self, repo: &str, log: &str) -> Vec<String> {
        super::super::log_failed_tests(self.patterns.get(repo), log)
    }

    /// Lists the Actions runs on `commit`, every page, and reads the log of
    /// each failed job of each failed run's latest attempt and, with
    /// `unfinished`, of each run still going.
    pub(super) fn job_logs(
        &self,
        repo: &str,
        commit: &CommitSha,
        unfinished: bool,
    ) -> Result<Vec<FailedLog>, PortError> {
        let mut logs = Vec::new();
        for run in self.ci_runs(repo, commit)? {
            let done = finished(&run.status, run.conclusion.as_deref());
            let wanted = match done {
                true => failed_conclusion(&run.status, run.conclusion.as_deref()),
                false => unfinished,
            };
            if !wanted {
                continue;
            }
            logs.extend(self.run_logs(repo, run.id, run.run_attempt, &run.name, done)?);
        }
        Ok(logs)
    }

    /// The failed jobs' logs of one attempt of an Actions run.
    pub(super) fn run_logs(
        &self,
        repo: &str,
        run: i64,
        attempt: u32,
        workflow: &str,
        done: bool,
    ) -> Result<Vec<FailedLog>, PortError> {
        let mut logs = Vec::new();
        for job in self.jobs(repo, run, attempt)? {
            if !job.failed(done) {
                continue;
            }
            let answer = self.call(
                App::Agents,
                repo,
                "GET",
                "/repos/{owner}/{repo}/actions/jobs/{job_id}/logs",
                &format!("/repos/{repo}/actions/jobs/{}/logs", job.id),
                None,
            )?;
            let log = match answer.ok() {
                true => answer.body,
                false => String::new(),
            };
            logs.push(FailedLog {
                run,
                workflow: workflow.to_string(),
                job: job.name,
                log,
                run_unfinished: !done,
            });
        }
        Ok(logs)
    }

    /// The jobs of one attempt of an Actions run.
    pub(super) fn jobs(&self, repo: &str, run: i64, attempt: u32) -> Result<Vec<Job>, PortError> {
        #[derive(Deserialize)]
        struct Jobs {
            jobs: Vec<Job>,
        }
        self.every_page(
            repo,
            "/repos/{owner}/{repo}/actions/runs/{run_id}/attempts/{attempt_number}/jobs",
            &format!("/repos/{repo}/actions/runs/{run}/attempts/{attempt}/jobs"),
            &format!("list the jobs of CI run {run}"),
            |jobs: Jobs| jobs.jobs,
        )
    }

    /// The open PR from the request's branch, if there is one.
    /// The agents App's own comment on issue or PR `number` whose first line
    /// is `marker`: its id and text. Reads the comments a page of 100 at a
    /// time. Only the App's own comment counts: anyone can write a marker, so
    /// a forged or quoted one is not it.
    pub(super) fn marked_comment(
        &self,
        repo: &str,
        number: impl Display,
        marker: &str,
    ) -> Result<Option<(i64, String)>, PortError> {
        #[derive(Deserialize)]
        struct Author {
            login: String,
        }
        #[derive(Deserialize)]
        struct Comment {
            #[serde(default)]
            id: i64,
            body: Option<String>,
            user: Option<Author>,
        }
        let route = "/repos/{owner}/{repo}/issues/{issue_number}/comments";
        let path = format!("/repos/{repo}/issues/{number}/comments");
        let what = format!("read the comments on #{number}");
        for page in 1.. {
            let comments: Vec<Comment> = self
                .call(
                    App::Agents,
                    repo,
                    "GET",
                    route,
                    &format!(
                        "{path}?{}",
                        query(&[("per_page", &PAGE.to_string()), ("page", &page.to_string())])
                    ),
                    None,
                )?
                .expect_ok(&what)?
                .json(&what)?;
            // The calls above have found the installation, so its login is known.
            let me = self.login(App::Agents, repo)?;
            let found = comments.iter().find(|comment| {
                let mine = comment.user.as_ref().is_some_and(|user| user.login == me);
                let marked = comment
                    .body
                    .as_deref()
                    .and_then(|text| text.lines().next())
                    .is_some_and(|line| line == marker);
                mine && marked
            });
            if let Some(comment) = found {
                return Ok(Some((comment.id, comment.body.clone().unwrap_or_default())));
            }
            if comments.len() < PAGE {
                break;
            }
        }
        Ok(None)
    }

    /// Comment `body` on issue or PR `number` after `marker`, unless the agents
    /// App has already commented with `marker` as its first line.
    pub(super) fn post_once(
        &self,
        repo: &str,
        number: impl Display,
        marker: &str,
        body: &str,
    ) -> Result<(), PortError> {
        if self.marked_comment(repo, &number, marker)?.is_some() {
            return Ok(());
        }
        self.post_comment(repo, number, &format!("{marker}\n\n{body}"))
    }

    pub(super) fn post_comment(
        &self,
        repo: &str,
        number: impl Display,
        text: &str,
    ) -> Result<(), PortError> {
        self.call(
            App::Agents,
            repo,
            "POST",
            "/repos/{owner}/{repo}/issues/{issue_number}/comments",
            &format!("/repos/{repo}/issues/{number}/comments"),
            Some(&json!({ "body": text })),
        )?
        .expect_ok(&format!("comment on #{number}"))?;
        Ok(())
    }

    pub(super) fn find_open_pr(&self, request: &OpenPr) -> Result<Option<PrNumber>, PortError> {
        let open = self.pulls(&request.repo, &request.branch, "open")?;
        Ok(open.first().map(|pull| PrNumber(pull.number)))
    }

    /// The PRs whose head is `branch` in `state`, newest first.
    pub(super) fn pulls(
        &self,
        repo: &str,
        branch: &str,
        state: &str,
    ) -> Result<Vec<Pull>, PortError> {
        let owner = repo.split('/').next().unwrap_or(repo);
        let what = format!("look for the {state} PRs from {branch}");
        let head = format!("{owner}:{branch}");
        self.call(
            App::Agents,
            repo,
            "GET",
            "/repos/{owner}/{repo}/pulls",
            &format!(
                "/repos/{repo}/pulls?{}",
                query(&[("state", state), ("head", &head)])
            ),
            None,
        )?
        .expect_ok(&what)?
        .json(&what)
    }

    /// The login `app`'s own comments carry on `repo`. Known once a call as
    /// `app` on `repo` has made its token.
    pub(super) fn login(&self, app: App, repo: &str) -> Result<String, PortError> {
        let found = self
            .caches()
            .installations
            .get(&(app, repo.to_string()))
            .cloned();
        match found {
            Some(installation) => Ok(installation.login),
            None => {
                self.token(app, repo)?;
                self.login(app, repo)
            }
        }
    }
}
