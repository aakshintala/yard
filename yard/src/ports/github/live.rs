//! The GitHub adapter: the REST API, authenticated as a GitHub App.
//!
//! Two Apps act. The agents App opens and merges PRs and reads them; the
//! reviewer App only posts the review status, so a lane cannot approve itself.
//! Each request is passed to a logging hook, and an answer that says "rate
//! limited" is retried after the wait it gives, a bounded number of times.

mod auth;
#[cfg(test)]
pub(crate) mod stub;
#[cfg(test)]
pub(crate) mod tests;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt::Display;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ureq::http::{Request, Response};

use super::{
    BaseCi, Check, CheckState, CommentWrite, FailedLog, FailedTestPattern, GitHub, Issue,
    IssueClose, IssueComment, IssueState, IssueWrite, Mergeable, NewIssue, OpenPr, PolledIssue,
    PrSnapshot, PrState, Rerun, Reruns, ReviewStatus, RunAttempt, Squash,
};
use crate::ports::PortError;
use crate::ports::clock::Clock;
use crate::store::{GithubCall, StoreError, stamp_before};
use crate::types::{CommitSha, IssueNumber, LockWatch, PrNumber, TicketId, Timestamp};

/// The commit status context the review status is posted under. The ruleset
/// on `main` requires it, pinned to the reviewer App.
pub const REVIEW_CONTEXT: &str = "yard/review";

/// The longest a post or merge under the review gate takes, token and
/// installation lookups, rate-limit sleeps and retries included: what `yard
/// review trust-on` waits for, at most. A gated call starts no request after
/// [`GATED_START_BEFORE`] and each of its requests ends within
/// [`GATED_REQUEST_TIMEOUT`], so the whole call ends within this.
pub const GITHUB_TIMEOUT: Duration = Duration::from_secs(30);

/// How long one request of a gated call may take.
const GATED_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// A gated call sends no request, and sleeps no wait, that begins after this
/// much of its time is spent.
const GATED_START_BEFORE: Duration =
    Duration::from_secs(GITHUB_TIMEOUT.as_secs() - GATED_REQUEST_TIMEOUT.as_secs());

/// How long one request may take. A merge request is sent only with more than
/// this left on the merge lock's lease (`GitHub::merge_unless_lost`).
const REQUEST_TIMEOUT: Duration = GITHUB_TIMEOUT;

/// Retries after a rate-limit answer, on top of the first try.
const RETRIES: u32 = 3;
/// The longest the adapter sleeps for a rate limit. A longer wait is returned
/// at once as [`PortError::RateLimited`]: the conductor holds a claim on the
/// ticket, and a sleep that outlasts it lets another lane take the ticket.
const LONGEST_WAIT: Duration = Duration::from_secs(60);
/// The wait GitHub asks for when a secondary rate limit gives no time: at
/// least a minute, and longer on each repeat, which the budget above makes a
/// [`PortError::RateLimited`] for the conductor to wait out.
const DEFAULT_WAIT: Duration = Duration::from_secs(60);
/// The wait after a 5xx answer or a failed connection: GitHub or the network
/// is down, and the pass is tried again after this long.
const OUTAGE_WAIT: Duration = Duration::from_secs(60);
/// An installation token lasts an hour; it is renewed after this long.
const TOKEN_LIFE: Duration = Duration::from_secs(50 * 60);
/// How long a scoped token is held: GitHub's hour, and some slack.
const SCOPED_HELD: Duration = Duration::from_secs(70 * 60);

/// One GitHub App: its id and where its private key file is. The key is read
/// from the file each time a token is made, and never logged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppConfig {
    pub app_id: u64,
    /// The key file, or why there is none (`key_credential` with no
    /// `$CREDENTIALS_DIRECTORY`): a call that needs it fails with this.
    pub key_path: Result<PathBuf, String>,
}

/// An installation token as GitHub made it: what `yard gh-token` answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GhToken {
    pub token: String,
    /// When it stops working: the ISO 8601 UTC time GitHub gives.
    pub expires_at: String,
}

/// Asks `yardd` for a token on a repo: `yard gh-token` over the socket.
pub type FetchToken = Box<dyn Fn(&str) -> Result<GhToken, PortError>>;

/// Where the agents App's installation tokens come from.
pub enum TokenSource {
    /// The App's key, in `yardd`: a JWT signed with it buys each token.
    Key(AppConfig),
    /// `yard gh-token`, in a worker, which holds no key. `login` is the
    /// login the App's own comments carry (`<slug>[bot]`): finding it needs
    /// the key.
    GhToken { fetch: FetchToken, login: String },
}

impl std::fmt::Debug for TokenSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TokenSource::Key(app) => f.debug_tuple("Key").field(app).finish(),
            TokenSource::GhToken { login, .. } => {
                f.debug_struct("GhToken").field("login", login).finish()
            }
        }
    }
}

#[derive(Debug)]
pub struct LiveConfig {
    /// The API root, `https://api.github.com` for github.com.
    pub api: String,
    /// The branch PRs are opened against.
    pub base_branch: String,
    /// Opens, reads and merges PRs.
    pub agents: TokenSource,
    /// Posts the review status and nothing else.
    pub reviewer: AppConfig,
}

/// Called once for every request sent, retries included. A failure is
/// reported on stderr once; it never fails the call.
pub type CallLog = Box<dyn Fn(&GithubCall) -> Result<(), StoreError>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum App {
    Agents,
    Reviewer,
}

impl App {
    fn name(self) -> &'static str {
        match self {
            App::Agents => "agents",
            App::Reviewer => "reviewer",
        }
    }
}

/// An App's installation on a repo: its id, and the login the App's own
/// comments carry (`<slug>[bot]`).
#[derive(Clone)]
struct Installation {
    id: i64,
    login: String,
}

struct Token {
    value: String,
    renew_at: Timestamp,
}

#[derive(Default)]
struct Caches {
    /// Installation ids by App and repo; they do not change.
    installations: HashMap<(App, String), Installation>,
    tokens: HashMap<(App, String), Token>,
    /// Scoped tokens `yard gh-token` handed out. They are never used again,
    /// but a job may put one in text yard sends, so they are held until they
    /// have expired, for [`GitHub::held_tokens`].
    scoped: Vec<Token>,
}

/// The installation ids and tokens, kept by App and repo. One cache is shared
/// by every [`LiveGitHub`] a process builds, so a token is made once and
/// renewed on schedule, not made again for each pass.
#[derive(Clone, Default)]
pub struct TokenCache(Arc<Shared>);

impl TokenCache {
    /// Hold `value` until `until`, as a scoped token is, for a test.
    #[cfg(test)]
    pub(crate) fn hold(&self, value: &str, until: Timestamp) {
        let mut caches = self.0.caches.lock().unwrap_or_else(PoisonError::into_inner);
        caches.scoped.push(Token {
            value: value.to_string(),
            renew_at: until,
        });
    }

    /// Every token the cache holds that has not run out at `now`, and every
    /// scoped token `yard gh-token` handed out: the values redaction must
    /// remove from any text.
    pub fn held(&self, now: Timestamp) -> Vec<String> {
        let caches = self.0.caches.lock().unwrap_or_else(PoisonError::into_inner);
        let scoped = caches.scoped.iter().filter(|held| now < held.renew_at);
        caches
            .tokens
            .values()
            .chain(scoped)
            .map(|token| token.value.clone())
            .collect()
    }
}

#[derive(Default)]
struct Shared {
    caches: Mutex<Caches>,
    /// Held while a token is made, so passes that find the same token missing
    /// make one between them.
    minting: Mutex<()>,
}

pub struct LiveGitHub {
    config: LiveConfig,
    http: ureq::Agent,
    /// The agent of a gated call: its requests time out sooner.
    gated_http: ureq::Agent,
    /// While a post or merge under the review gate is made: when it began,
    /// and the rate-limit time slept so far. See [`GITHUB_TIMEOUT`].
    gated: Cell<Option<(Timestamp, Duration)>>,
    /// While a bounded read is made ([`GitHub::fetch_pr_within`]): when it
    /// began, and how long it may take in all.
    within: Cell<Option<(Timestamp, Duration)>>,
    clock: Arc<dyn Clock>,
    log: CallLog,
    /// Whether a failure to write the call log has been reported yet.
    log_failed: Cell<bool>,
    /// The last failure to write the call log, kept for the caller that
    /// must not go on without a record (`scoped_token`).
    log_error: RefCell<Option<String>>,
    warn: Box<dyn Fn(&str)>,
    sleep: Box<dyn Fn(Duration)>,
    /// The ticket calls are made for now, set by `ForTicket`.
    ticket: Cell<Option<TicketId>>,
    /// The watch on the merge lock while a merge call holds it
    /// (`merge_unless_lost`): `send` does not send, or send again, once the
    /// lock is lost or its lease has no more than a request's timeout left.
    watch: RefCell<Option<Arc<LockWatch>>>,
    /// Who the calls are made for, set by [`LiveGitHub::with_actor`].
    actor: Option<String>,
    cache: TokenCache,
    /// Each repo's `failed_test_pattern`, read as the local check reads it.
    /// A repo with none has its CI logs read with the libtest line.
    patterns: HashMap<String, FailedTestPattern>,
}

/// One request as it went: the status and rate limit when an answer came, and
/// the answer read in full with the wait it asks for, or why it failed.
struct Attempt {
    status: Option<u16>,
    remaining: Option<i64>,
    result: Result<(Answer, Option<Duration>), PortError>,
}

/// An answer read in full.
struct Answer {
    status: u16,
    body: String,
}

impl Answer {
    fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    fn json<T: DeserializeOwned>(&self, what: &str) -> Result<T, PortError> {
        serde_json::from_str(&self.body)
            .map_err(|error| failed(format!("{what}: unexpected answer: {error}")))
    }

    /// GitHub's `message` field, or the body when there is none.
    fn message(&self) -> String {
        #[derive(Deserialize)]
        struct Message {
            message: String,
        }
        serde_json::from_str::<Message>(&self.body)
            .map(|answer| answer.message)
            .unwrap_or_else(|_| self.body.clone())
    }

    /// A GraphQL answer whose `errors` name a rate limit: type `RATE_LIMITED`,
    /// or a message that says so (GitHub's secondary limits give only text).
    fn graphql_rate_limited(&self) -> bool {
        #[derive(Deserialize)]
        struct Errors {
            #[serde(default)]
            errors: Vec<GraphqlError>,
        }
        #[derive(Deserialize)]
        struct GraphqlError {
            #[serde(default, rename = "type")]
            kind: String,
            #[serde(default)]
            message: String,
        }
        serde_json::from_str::<Errors>(&self.body).is_ok_and(|answer| {
            answer.errors.iter().any(|error| {
                error.kind == "RATE_LIMITED" || error.message.to_lowercase().contains("rate limit")
            })
        })
    }

    /// Fail unless the status is 2xx.
    fn expect_ok(self, what: &str) -> Result<Answer, PortError> {
        if self.ok() {
            Ok(self)
        } else {
            Err(failed(format!(
                "{what}: GitHub answered {}: {}",
                self.status,
                self.message()
            )))
        }
    }
}

fn failed(message: String) -> PortError {
    PortError::Failed {
        port: "github",
        message,
    }
}

/// GitHub or the network is down: a wait, not a failure, so an outage does
/// not count toward a ticket's errors in a row (#172).
fn unavailable(message: String) -> PortError {
    PortError::RateLimited {
        port: "github",
        wait: OUTAGE_WAIT,
        message,
        held_by: crate::ports::HeldBy::Port,
    }
}

impl LiveGitHub {
    pub fn new(config: LiveConfig, clock: Arc<dyn Clock>, log: CallLog) -> LiveGitHub {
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
    pub fn with_failed_test_patterns(
        mut self,
        patterns: HashMap<String, FailedTestPattern>,
    ) -> LiveGitHub {
        self.patterns = patterns;
        self
    }

    /// Keep installations and tokens in `cache`, which other instances share.
    pub fn with_cache(mut self, cache: TokenCache) -> LiveGitHub {
        self.cache = cache;
        self
    }

    /// The caches, for one lookup or update: never held across a request.
    fn caches(&self) -> MutexGuard<'_, Caches> {
        self.cache
            .0
            .caches
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Replace how a rate-limit wait is slept, so a test need not wait.
    pub fn with_sleep(mut self, sleep: Box<dyn Fn(Duration)>) -> LiveGitHub {
        self.sleep = sleep;
        self
    }

    /// Log every call as made for `actor`: the caller of `yard gh-token`.
    pub fn with_actor(mut self, actor: String) -> LiveGitHub {
        self.actor = Some(actor);
        self
    }

    /// Replace where the call-log warning goes, so a test can read it.
    pub fn with_warn(mut self, warn: Box<dyn Fn(&str)>) -> LiveGitHub {
        self.warn = warn;
        self
    }

    /// The check runs and the commit statuses on `reference`, a commit or a
    /// branch: two calls, plus one for each further page of 100, plus one for
    /// each failed Actions check, to learn its run, attempt and platform.
    fn checks(&self, repo: &str, reference: &str) -> Result<Vec<Check>, PortError> {
        self.read_checks(repo, reference, false)
    }

    /// [`Self::checks`], and with `pending` also one call for each
    /// unfinished Actions check, for the run and platform an alert names.
    fn read_checks(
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
        for run in &runs {
            let state = run.state();
            let actions = run.app.as_ref().is_some_and(|app| app.slug == ACTIONS);
            let (run_attempt, platform) = match state {
                CheckState::Failed if actions => self.job_run(repo, run.id)?,
                CheckState::Pending if actions && pending => self.job_run(repo, run.id)?,
                _ => (None, None),
            };
            checks.push(Check {
                name: run.name.clone(),
                state,
                run: run_attempt,
                queued: run.queued(),
                platform,
                conclusion: match run.status.as_str() {
                    "completed" => run.conclusion.clone(),
                    _ => None,
                },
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

    /// The run and attempt of the Actions job behind check run `id`, and the
    /// platform its runner labels name: an Actions check run's id is its
    /// job's id. `None` when GitHub has no such job.
    fn job_run(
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
        Ok((
            Some(RunAttempt {
                run: job.run_id,
                attempt: job.run_attempt,
            }),
            platform,
        ))
    }

    /// Every page of the repo's issues in `state` (`open` or `closed`),
    /// oldest first; GitHub lists pull requests as issues too, and those are
    /// left out.
    fn issues(&self, repo: &str, state: &str) -> Result<Vec<Issue>, PortError> {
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
    fn list_issues(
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

    /// The number of the repo's milestone titled `title`, open or closed;
    /// made when there is none.
    fn milestone_number(&self, repo: &str, title: &str) -> Result<i64, PortError> {
        #[derive(Deserialize)]
        struct Listed {
            number: i64,
            title: String,
        }
        let listed: Vec<Listed> = self.every_page(
            repo,
            "/repos/{owner}/{repo}/milestones",
            &format!("/repos/{repo}/milestones?{}", query(&[("state", "all")])),
            "list the milestones",
            |page: Vec<Listed>| page,
        )?;
        if let Some(found) = listed.into_iter().find(|listed| listed.title == title) {
            return Ok(found.number);
        }
        let what = format!("make the milestone {title:?}");
        let made: Listed = self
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
    pub fn branch_head(&self, repo: &str, branch: &str) -> Result<Option<CommitSha>, PortError> {
        #[derive(Deserialize)]
        struct Object {
            sha: String,
        }
        #[derive(Deserialize)]
        struct Ref {
            object: Object,
        }
        let what = format!("read the head of {branch}");
        let answer = self.call(
            App::Agents,
            repo,
            "GET",
            "/repos/{owner}/{repo}/git/ref/{ref}",
            &format!("/repos/{repo}/git/ref/heads/{branch}"),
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
    fn every_page<P: DeserializeOwned, T>(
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
    fn ci_runs(&self, repo: &str, commit: &CommitSha) -> Result<Vec<CiRun>, PortError> {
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
    /// `job:<workflow>/<job>`, so a rerun it passes still sights a flake.
    fn first_attempt_tests(
        &self,
        repo: &str,
        run: &CiRun,
        tests: &mut Vec<String>,
    ) -> Result<(), PortError> {
        for job in self
            .jobs(repo, run.id, 1)?
            .iter()
            .filter(|job| failed_conclusion(&job.status, job.conclusion.as_deref()))
        {
            let log = self.call(
                App::Agents,
                repo,
                "GET",
                "/repos/{owner}/{repo}/actions/jobs/{job_id}/logs",
                &format!("/repos/{repo}/actions/jobs/{}/logs", job.id),
                None,
            )?;
            let mut names = if log.ok() {
                self.log_tests(repo, &log.body)
            } else {
                Vec::new()
            };
            if names.is_empty() && !job.name.is_empty() {
                names.push(format!("job:{}/{}", run.name, job.name));
            }
            for name in names {
                if !tests.contains(&name) {
                    tests.push(name);
                }
            }
        }
        Ok(())
    }

    /// The tests a CI job log names as failed: with `repo`'s
    /// `failed_test_pattern`, else the libtest line. GitHub puts a timestamp
    /// before each line; a pattern is matched against the line without it.
    fn log_tests(&self, repo: &str, log: &str) -> Vec<String> {
        super::log_failed_tests(self.patterns.get(repo), log)
    }

    /// The jobs of one attempt of an Actions run.
    fn jobs(&self, repo: &str, run: i64, attempt: u32) -> Result<Vec<Job>, PortError> {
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
    fn marked_comment(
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
    fn post_once(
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

    fn post_comment(&self, repo: &str, number: impl Display, text: &str) -> Result<(), PortError> {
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

    fn find_open_pr(&self, request: &OpenPr) -> Result<Option<PrNumber>, PortError> {
        let open = self.pulls(&request.repo, &request.branch, "open")?;
        Ok(open.first().map(|pull| PrNumber(pull.number)))
    }

    /// The PRs whose head is `branch` in `state`, newest first.
    fn pulls(&self, repo: &str, branch: &str, state: &str) -> Result<Vec<Pull>, PortError> {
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
    fn login(&self, app: App, repo: &str) -> Result<String, PortError> {
        if let (App::Agents, TokenSource::GhToken { login, .. }) = (app, &self.config.agents) {
            return Ok(login.clone());
        }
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

    /// The key of `app`. The agents App has none in a worker.
    fn app(&self, app: App) -> Result<&AppConfig, PortError> {
        match (app, &self.config.agents) {
            (App::Agents, TokenSource::Key(config)) => Ok(config),
            (App::Agents, TokenSource::GhToken { .. }) => Err(failed(
                "the agents App's key is in yardd, not here".to_string(),
            )),
            (App::Reviewer, _) => Ok(&self.config.reviewer),
        }
    }

    /// A request to the repo's API as `app`, with an installation token. A
    /// 401 on a cached token means GitHub no longer takes it: the token is
    /// dropped and a new one made, and the request is sent once more.
    fn call(
        &self,
        app: App,
        repo: &str,
        method: &'static str,
        route: &'static str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Answer, PortError> {
        let token = self.token(app, repo)?;
        let answer = self.send(app, &token, method, route, path, body)?;
        if answer.status != 401 {
            return Ok(answer);
        }
        self.caches().tokens.remove(&(app, repo.to_string()));
        let token = self.token(app, repo)?;
        self.send(app, &token, method, route, path, body)
    }

    /// A request authenticated with a JWT as `app`. Each JWT is signed just
    /// before it is sent. A 401 gets one more try with a JWT signed afresh.
    fn send_as_app(
        &self,
        app: App,
        method: &'static str,
        route: &'static str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Answer, PortError> {
        let config = self.app(app)?;
        let key_path = config
            .key_path
            .as_ref()
            .map_err(|why| failed(format!("the key for App {}: {why}", config.app_id)))?;
        let sign = || auth::jwt(app.name(), config.app_id, key_path, self.clock.as_ref());
        let answer = self.send(app, &sign()?, method, route, path, body)?;
        if answer.status != 401 {
            return Ok(answer);
        }
        self.send(app, &sign()?, method, route, path, body)
    }

    /// The installation token for `app` on `repo`: the cached one until it is
    /// near its hour, then a new one.
    fn token(&self, app: App, repo: &str) -> Result<String, PortError> {
        let key = (app, repo.to_string());
        let fresh = || {
            let now = self.clock.now();
            let caches = self.caches();
            let token = caches.tokens.get(&key)?;
            (now < token.renew_at).then(|| token.value.clone())
        };
        if let Some(value) = fresh() {
            return Ok(value);
        }
        // Another pass may be making this token: wait for it, then look again.
        let _minting = (self.cache.0.minting)
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(value) = fresh() {
            return Ok(value);
        }
        let now = self.clock.now();
        let value = match (app, &self.config.agents) {
            (App::Agents, TokenSource::GhToken { fetch, .. }) => fetch(repo)?.token,
            _ => self.access_token(app, repo, None)?.token,
        };
        self.caches().tokens.insert(
            key,
            Token {
                value: value.clone(),
                renew_at: now.plus(TOKEN_LIFE),
            },
        );
        Ok(value)
    }

    /// A new token of the agents App on `repo` alone with `permissions`,
    /// never reused: what `yard gh-token` hands out. Needs the key. Its value
    /// is kept in the cache, for [`GitHub::held_tokens`] only.
    /// A token whose issuing calls could not be logged is withheld: every
    /// token has an actor-attributed record.
    pub fn scoped_token(&self, repo: &str, permissions: &Value) -> Result<GhToken, PortError> {
        *self.log_error.borrow_mut() = None;
        let issued = self.access_token(App::Agents, repo, Some(permissions))?;
        if let Some(error) = self.log_error.borrow_mut().take() {
            return Err(failed(format!(
                "a token was issued for {repo} but its calls cannot be logged, so it is withheld: {error}"
            )));
        }
        let now = self.clock.now();
        let mut caches = self.caches();
        caches.scoped.retain(|held| now < held.renew_at);
        caches.scoped.push(Token {
            value: issued.token.clone(),
            renew_at: now.plus(SCOPED_HELD),
        });
        drop(caches);
        Ok(issued)
    }

    /// The App's installation on `repo`, found once with a JWT.
    fn installation(&self, app: App, repo: &str) -> Result<Installation, PortError> {
        let key = (app, repo.to_string());
        if let Some(installation) = self.caches().installations.get(&key).cloned() {
            return Ok(installation);
        }
        #[derive(Deserialize)]
        struct Found {
            id: i64,
            app_slug: String,
        }
        let what = format!("find the {} App's installation on {repo}", app.name());
        let answer = self
            .send_as_app(
                app,
                "GET",
                "/repos/{owner}/{repo}/installation",
                &format!("/repos/{repo}/installation"),
                None,
            )?
            .expect_ok(&what)?;
        let found = answer.json::<Found>(&what)?;
        let installation = Installation {
            id: found.id,
            login: format!("{}[bot]", found.app_slug),
        };
        self.caches()
            .installations
            .insert(key, installation.clone());
        Ok(installation)
    }

    /// A new installation token for `app` on `repo` alone, with
    /// `permissions` when given and the installation's own otherwise.
    fn access_token(
        &self,
        app: App,
        repo: &str,
        permissions: Option<&Value>,
    ) -> Result<GhToken, PortError> {
        let installation_id = self.installation(app, repo)?.id;
        let name = repo.rsplit('/').next().unwrap_or(repo);
        let mut body = json!({ "repositories": [name] });
        if let Some(permissions) = permissions {
            body["permissions"] = permissions.clone();
        }
        let what = format!("make a token for the {} App", app.name());
        let answer = self
            .send_as_app(
                app,
                "POST",
                "/app/installations/{installation_id}/access_tokens",
                &format!("/app/installations/{installation_id}/access_tokens"),
                Some(&body),
            )?
            .expect_ok(&what)?;
        answer.json::<GhToken>(&what)
    }

    /// Send one request, log it, and retry while GitHub says to wait.
    fn send(
        &self,
        app: App,
        bearer: &str,
        method: &'static str,
        route: &'static str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Answer, PortError> {
        let url = format!("{}{path}", self.config.api.trim_end_matches('/'));
        let mut attempt = 0;
        // All the retries of one call sleep no longer than this in total, so a
        // call cannot outlast the conductor's claim.
        let mut slept = Duration::ZERO;
        loop {
            if self
                .watch
                .borrow()
                .as_ref()
                .is_some_and(|watch| !watch.holds_for(self.clock.now(), REQUEST_TIMEOUT))
            {
                return Err(PortError::LockLost { port: "github" });
            }
            if self.within_left().is_some_and(|left| left.is_zero()) {
                return Err(unavailable(format!(
                    "{method} {route}: the read used the time it was given"
                )));
            }
            if self.gated_spent() >= GATED_START_BEFORE {
                return Err(unavailable(format!(
                    "{method} {route}: the call under the review gate used its time"
                )));
            }
            let sent = self.send_once(bearer, method, &url, body);
            self.log_call(GithubCall {
                app: app.name().to_string(),
                method: method.to_string(),
                route: route.to_string(),
                status: sent.status,
                remaining: sent.remaining,
                ticket: self.ticket.get(),
                actor: self.actor.clone(),
                outcome: None,
            });
            let (answer, wait) = sent.result?;
            if answer.status >= 500 {
                return Err(unavailable(format!(
                    "{method} {route}: GitHub answered {}: {}",
                    answer.status,
                    answer.message()
                )));
            }
            match wait {
                Some(wait)
                    if attempt < RETRIES
                        && slept + wait <= LONGEST_WAIT
                        && self.within_left().is_none_or(|left| wait < left)
                        && (self.gated.get().is_none()
                            || self.gated_spent() + wait < GATED_START_BEFORE) =>
                {
                    (self.sleep)(wait);
                    slept += wait;
                    if let Some((began, tally)) = self.gated.get() {
                        self.gated.set(Some((began, tally + wait)));
                    }
                    attempt += 1;
                }
                Some(wait) => {
                    return Err(PortError::RateLimited {
                        port: "github",
                        wait,
                        message: format!(
                            "{method} {route}: status {}, after {attempt} retries: {}",
                            answer.status,
                            answer.message()
                        ),
                        held_by: crate::ports::HeldBy::Port,
                    });
                }
                None => return Ok(answer),
            }
        }
    }

    /// Write one call-log row. A failure is reported once and the call goes on.
    fn log_call(&self, call: GithubCall) {
        if let Err(error) = (self.log)(&call) {
            *self.log_error.borrow_mut() = Some(error.to_string());
            if !self.log_failed.replace(true) {
                (self.warn)(&format!(
                    "yard: the GitHub call log cannot be written, further failures are not reported: {error}"
                ));
            }
        }
    }

    /// One request. The status and rate limit are kept even when the body
    /// cannot be read, so the call log shows the answer that came.
    ///
    /// A merge call is never given up while its request is on the wire,
    /// even when the merge lock's keeper sets its flag meanwhile: the
    /// request cannot be taken back, and the lock is held until it ends so
    /// no other merge lands before it. The request ends at the timeout, and
    /// `send` sent it only with more than the timeout left on the lease.
    fn send_once(&self, bearer: &str, method: &str, url: &str, body: Option<&Value>) -> Attempt {
        if let Some(left) = self.within_left() {
            let bounded: ureq::Agent = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .timeout_global(Some(left.min(REQUEST_TIMEOUT)))
                .user_agent("yard")
                .build()
                .into();
            return attempt(&bounded, &*self.clock, bearer, method, url, body);
        }
        let http = match self.gated.get() {
            Some(_) => &self.gated_http,
            None => &self.http,
        };
        attempt(http, &*self.clock, bearer, method, url, body)
    }

    /// What is left of the time a bounded read was given; `None` for any
    /// other call.
    fn within_left(&self) -> Option<Duration> {
        let (began, within) = self.within.get()?;
        let passed = u64::try_from(self.clock.now().0.saturating_sub(began.0)).unwrap_or(0);
        Some(within.saturating_sub(Duration::from_millis(passed)))
    }

    /// Time a call under the review gate has used so far; zero for any other.
    fn gated_spent(&self) -> Duration {
        let Some((began, slept)) = self.gated.get() else {
            return Duration::ZERO;
        };
        let now = self.clock.now();
        let passed = u64::try_from(now.0.saturating_sub(began.0)).unwrap_or(0);
        Duration::from_millis(passed) + slept
    }

    /// Run `call` as a call under the review gate: bounded by
    /// [`GITHUB_TIMEOUT`] as a whole.
    fn gated<T>(&self, call: impl FnOnce() -> T) -> T {
        self.gated.set(Some((self.clock.now(), Duration::ZERO)));
        let result = call();
        self.gated.set(None);
        result
    }
}

fn attempt(
    http: &ureq::Agent,
    clock: &dyn Clock,
    bearer: &str,
    method: &str,
    url: &str,
    body: Option<&Value>,
) -> Attempt {
    let transport = |error: ureq::Error| unavailable(format!("{method} {url}: {error}"));
    let mut response = match exchange(http, bearer, method, url, body) {
        Ok(response) => response,
        Err(error) => {
            return Attempt {
                status: None,
                remaining: None,
                result: Err(error),
            };
        }
    };
    let status = response.status().as_u16();
    let remaining = header(&response, "x-ratelimit-remaining");
    let wait = rate_limit_wait(clock, &response);
    let header_wait = header_wait(clock, &response);
    let result = match response.body_mut().read_to_string() {
        Ok(body) => {
            let answer = Answer { status, body };
            // GitHub answers a GraphQL rate limit with 200 and an `errors`
            // list: the headers give the wait, and a minute stands in when
            // they give none.
            let wait = wait.or_else(|| {
                (status == 200 && url.ends_with("/graphql") && answer.graphql_rate_limited())
                    .then(|| header_wait.unwrap_or(DEFAULT_WAIT))
            });
            let wait = wait.or_else(|| {
                let secondary = status == 403
                    && answer
                        .message()
                        .to_lowercase()
                        .contains("secondary rate limit");
                (status == 429 || secondary).then_some(DEFAULT_WAIT)
            });
            Ok((answer, wait))
        }
        // A 401 is retried whatever its body says, so an unreadable body
        // still answers it. The read error stands in for the body.
        Err(error) if status == 401 => Ok((
            Answer {
                status,
                body: format!("the body cannot be read: {error}"),
            },
            None,
        )),
        Err(error) => Err(transport(error)),
    };
    Attempt {
        status: Some(status),
        remaining,
        result,
    }
}

fn exchange(
    http: &ureq::Agent,
    bearer: &str,
    method: &str,
    url: &str,
    body: Option<&Value>,
) -> Result<Response<ureq::Body>, PortError> {
    let transport = |error: ureq::Error| unavailable(format!("{method} {url}: {error}"));
    let request = Request::builder()
        .method(method)
        .uri(url)
        .header("accept", "application/vnd.github+json")
        .header("x-github-api-version", "2022-11-28")
        .header("authorization", format!("Bearer {bearer}"));
    match body {
        Some(body) => {
            let request = request
                .header("content-type", "application/json")
                .body(body.to_string())
                .map_err(|error| failed(error.to_string()))?;
            http.run(request).map_err(transport)
        }
        None => {
            let request = request
                .body(())
                .map_err(|error| failed(error.to_string()))?;
            http.run(request).map_err(transport)
        }
    }
}

/// The wait a 403 or 429 answer gives: `retry-after`, or the time to
/// `x-ratelimit-reset` when no requests are left. `None` for anything else,
/// so a 403 that is a missing permission is not retried.
fn rate_limit_wait(clock: &dyn Clock, response: &Response<ureq::Body>) -> Option<Duration> {
    if !matches!(response.status().as_u16(), 403 | 429) {
        return None;
    }
    header_wait(clock, response)
}

/// The wait the rate-limit headers give, whatever the status: `retry-after`,
/// or the time to `x-ratelimit-reset` when no requests are left.
fn header_wait(clock: &dyn Clock, response: &Response<ureq::Body>) -> Option<Duration> {
    if let Some(seconds) = header::<u64>(response, "retry-after") {
        return Some(Duration::from_secs(seconds));
    }
    if header::<i64>(response, "x-ratelimit-remaining") == Some(0) {
        let reset = header::<i64>(response, "x-ratelimit-reset")?;
        let millis = reset.saturating_mul(1_000) - clock.now().0;
        // One second past the reset, so the window has surely turned.
        return Some(Duration::from_millis(
            u64::try_from(millis).unwrap_or(0) + 1_000,
        ));
    }
    None
}

/// `text` percent-encoded: every byte but the unreserved ones, so it is one
/// query value or one path segment.
fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// A query string with every name and value percent-encoded, so a branch
/// named `fix/a&b` is searched as that and not as `fix/a`.
/// `text` as one segment of a URL path: every byte but an unreserved one
/// percent-encoded.
fn path_part(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (byte as char).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// An issue as GitHub's list and single-issue reads give it.
#[derive(Deserialize)]
struct ListedIssue {
    number: i64,
    title: String,
    body: Option<String>,
    labels: Vec<ListedName>,
    milestone: Option<ListedMilestone>,
    user: Option<ListedLogin>,
    closed_by: Option<ListedLogin>,
    pull_request: Option<Value>,
    #[serde(default)]
    state: String,
    #[serde(default)]
    updated_at: String,
}

#[derive(Deserialize)]
struct ListedLogin {
    login: String,
}

#[derive(Deserialize)]
struct ListedName {
    name: String,
}

#[derive(Deserialize)]
struct ListedMilestone {
    title: String,
}

impl ListedIssue {
    fn polled(self) -> PolledIssue {
        PolledIssue {
            issue: Issue {
                number: IssueNumber(self.number),
                title: self.title,
                body: self.body.unwrap_or_default(),
                labels: self.labels.into_iter().map(|label| label.name).collect(),
                milestone: self.milestone.map(|milestone| milestone.title),
                author: self.user.map(|user| user.login).unwrap_or_default(),
            },
            state: match self.state.as_str() {
                "closed" => IssueState::Closed,
                _ => IssueState::Open,
            },
            closed_by: self.closed_by.map(|user| user.login),
            updated_at: self.updated_at,
        }
    }
}

/// GitHub stops a workflow run after 35 days.
const LONGEST_RUN_MS: i64 = 35 * 24 * 60 * 60 * 1_000;

#[derive(Deserialize)]
struct BaseRun {
    head_sha: String,
    status: String,
    conclusion: Option<String>,
    #[serde(default)]
    updated_at: String,
}

#[derive(Deserialize)]
struct BaseRuns {
    workflow_runs: Vec<BaseRun>,
}

/// How many different commits have a run that finished `success` or
/// `failure` at or after `since`. A run whose time does not read is left
/// out.
fn commits_finished_since(runs: &[BaseRun], since: Timestamp) -> u32 {
    let commits: std::collections::BTreeSet<&str> = runs
        .iter()
        .filter(|run| {
            run.status == "completed"
                && matches!(run.conclusion.as_deref(), Some("success" | "failure"))
                && crate::store::parse_stamp(&run.updated_at).is_some_and(|at| at >= since)
        })
        .map(|run| run.head_sha.as_str())
        .collect();
    u32::try_from(commits.len()).unwrap_or(u32::MAX)
}

fn query(pairs: &[(&str, &str)]) -> String {
    let pairs: Vec<String> = pairs
        .iter()
        .map(|(name, value)| format!("{}={}", encode(name), encode(value)))
        .collect();
    pairs.join("&")
}

fn header<T: std::str::FromStr>(response: &Response<ureq::Body>, name: &str) -> Option<T> {
    response
        .headers()
        .get(name)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// The PR's mergeable state from REST's `mergeable` (`null` while GitHub
/// computes it) and `mergeable_state`, where `dirty` also means a conflict.
fn mergeable(mergeable: Option<bool>, state: Option<&str>) -> Mergeable {
    match (mergeable, state) {
        (Some(false), _) | (_, Some("dirty")) => Mergeable::Conflicting,
        (Some(true), _) => Mergeable::Mergeable,
        (None, _) => Mergeable::Unknown,
    }
}

#[derive(Deserialize)]
struct Pull {
    number: i64,
    state: String,
    merged_at: Option<String>,
    /// Set once GitHub has merged the PR (and, before that, to a test
    /// merge commit, which is not read).
    #[serde(default)]
    merge_commit_sha: Option<String>,
    head: Head,
    /// `null` while GitHub is still computing it.
    #[serde(default)]
    mergeable: Option<bool>,
    /// `behind` when the branch lacks commits on its base; absent or another
    /// word otherwise.
    #[serde(default)]
    mergeable_state: Option<String>,
    /// Whether the PR is a draft.
    #[serde(default)]
    draft: bool,
    /// The id GraphQL names the PR by.
    #[serde(default)]
    node_id: String,
}

#[derive(Deserialize)]
struct Head {
    sha: String,
}

/// GitHub's page size limit; a shorter page is the last one.
const PAGE: usize = 100;

#[derive(Deserialize)]
struct CheckRuns {
    check_runs: Vec<CheckRun>,
}

#[derive(Deserialize)]
struct CheckRun {
    id: i64,
    name: String,
    status: String,
    conclusion: Option<String>,
    app: Option<CheckApp>,
}

#[derive(Deserialize)]
struct CheckApp {
    slug: String,
}

/// The slug of the App GitHub Actions check runs belong to.
const ACTIONS: &str = "github-actions";

#[derive(Deserialize)]
struct Job {
    id: i64,
    #[serde(default)]
    name: String,
    status: String,
    conclusion: Option<String>,
}

/// One Actions run on a commit, at its latest attempt.
#[derive(Deserialize)]
struct CiRun {
    id: i64,
    /// The workflow's name.
    #[serde(default)]
    name: String,
    run_attempt: u32,
    status: String,
    conclusion: Option<String>,
}

/// The one definition of failed for a check run, an Actions run and a job:
/// completed, with any conclusion but success, neutral or skipped. So
/// `timed_out`, `cancelled` and `startup_failure` are failures.
fn failed_conclusion(status: &str, conclusion: Option<&str>) -> bool {
    status == "completed" && !matches!(conclusion, Some("success" | "neutral" | "skipped"))
}

#[derive(Deserialize)]
struct CombinedStatus {
    statuses: Vec<Status>,
}

#[derive(Deserialize)]
struct Status {
    context: String,
    state: String,
}

impl CheckRun {
    /// Not started: GitHub's `queued`, `waiting`, `pending` and `requested`.
    fn queued(&self) -> bool {
        matches!(
            self.status.as_str(),
            "queued" | "waiting" | "pending" | "requested"
        )
    }

    fn state(&self) -> CheckState {
        if failed_conclusion(&self.status, self.conclusion.as_deref()) {
            CheckState::Failed
        } else if self.status == "completed" {
            CheckState::Passed
        } else {
            CheckState::Pending
        }
    }
}

impl Status {
    fn state(&self) -> CheckState {
        match self.state.as_str() {
            "success" => CheckState::Passed,
            "pending" => CheckState::Pending,
            _ => CheckState::Failed,
        }
    }
}

impl LiveGitHub {
    /// A PR already open for the branch takes the request's title and body in
    /// one call: an earlier pass may have died with an edit unsaid.
    fn update_pr(&self, request: &OpenPr, pr: PrNumber) -> Result<(), PortError> {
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
    fn label_pr(&self, request: &OpenPr, pr: PrNumber) -> Result<(), PortError> {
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
    pub fn installation_permissions(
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

impl GitHub for LiveGitHub {
    fn open_pr(&self, request: &OpenPr) -> Result<PrNumber, PortError> {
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

    fn find_pr(&self, repo: &str, branch: &str) -> Result<Option<PrNumber>, PortError> {
        let pulls = self.pulls(repo, branch, "all")?;
        let open = pulls.iter().find(|pull| pull.state == "open");
        Ok(open.or(pulls.first()).map(|pull| PrNumber(pull.number)))
    }

    /// Three calls: the PR, then the check runs and the commit statuses on
    /// its head, plus one more for each further page of 100. The REST API has
    /// no one call that returns all three.
    fn fetch_pr(&self, repo: &str, pr: PrNumber) -> Result<PrSnapshot, PortError> {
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

    /// Squash-merge only if the head is still `head`. GitHub answers 409 when
    /// the head moved and 405 when the PR cannot be merged.
    fn merge(
        &self,
        repo: &str,
        pr: PrNumber,
        head: &CommitSha,
        squash: &Squash,
    ) -> Result<CommitSha, PortError> {
        #[derive(Deserialize)]
        struct Merged {
            sha: String,
        }
        let answer = self.gated(|| {
            self.call(
                App::Agents,
                repo,
                "PUT",
                "/repos/{owner}/{repo}/pulls/{pull_number}/merge",
                &format!("/repos/{repo}/pulls/{pr}/merge"),
                Some(&json!({
                    "merge_method": "squash",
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
            _ => {
                let what = format!("merge #{pr}");
                let merged: Merged = answer.expect_ok(&what)?.json(&what)?;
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
        let runs = self.ci_runs(repo, commit)?;
        let job_failed = |job: &Job| failed_conclusion(&job.status, job.conclusion.as_deref());
        for run in &runs {
            if run.run_attempt == 1
                && run.status != "completed"
                && self.jobs(repo, run.id, 1)?.iter().any(job_failed)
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

    /// Lists the Actions runs on `commit`, every page, and reads the log of
    /// each failed job of each failed run's latest attempt.
    fn failed_logs(&self, repo: &str, commit: &CommitSha) -> Result<Vec<FailedLog>, PortError> {
        let mut logs = Vec::new();
        for run in self.ci_runs(repo, commit)? {
            if !failed_conclusion(&run.status, run.conclusion.as_deref()) {
                continue;
            }
            for job in self.jobs(repo, run.id, run.run_attempt)? {
                if !failed_conclusion(&job.status, job.conclusion.as_deref()) {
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
                logs.push(FailedLog { job: job.name, log });
            }
        }
        Ok(logs)
    }

    fn open_issues(&self, repo: &str) -> Result<Vec<Issue>, PortError> {
        self.issues(repo, "open")
    }

    fn closed_issues(&self, repo: &str) -> Result<Vec<Issue>, PortError> {
        self.issues(repo, "closed")
    }

    fn issues_since(&self, repo: &str, since: Option<&str>) -> Result<Vec<PolledIssue>, PortError> {
        let mut pairs = vec![("state", "all"), ("sort", "updated"), ("direction", "asc")];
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
        #[derive(Deserialize)]
        struct Login {
            login: String,
        }
        #[derive(Deserialize)]
        struct Listed {
            body: Option<String>,
            user: Option<Login>,
            html_url: String,
            #[serde(default)]
            created_at: String,
        }
        let listed: Vec<Listed> = self.every_page(
            repo,
            "/repos/{owner}/{repo}/issues/{issue_number}/comments",
            &format!("/repos/{repo}/issues/{issue}/comments"),
            &format!("read the comments on #{issue}"),
            |page: Vec<Listed>| page,
        )?;
        Ok(listed
            .into_iter()
            .map(|comment| IssueComment {
                author: comment.user.map(|user| user.login).unwrap_or_default(),
                body: comment.body.unwrap_or_default(),
                url: comment.html_url,
                // A time that does not read is read as the newest there is:
                // the comment is taken as posted after anything it is
                // compared with.
                created_at: crate::store::parse_stamp(&comment.created_at)
                    .unwrap_or(Timestamp(i64::MAX)),
            })
            .collect())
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

    fn base_ci(&self, repo: &str) -> Result<BaseCi, PortError> {
        let checks = self.checks(repo, &self.config.base_branch)?;
        let states = || checks.iter().map(|check| check.state);
        Ok(
            if checks.is_empty() || states().any(|s| s == CheckState::Pending) {
                BaseCi::Pending
            } else if states().any(|s| s == CheckState::Failed) {
                BaseCi::Red
            } else {
                BaseCi::Green
            },
        )
    }

    fn base_failed(&self, repo: &str) -> Result<Vec<Check>, PortError> {
        let checks = self.checks(repo, &self.config.base_branch)?;
        Ok(checks
            .into_iter()
            .filter(|check| check.state == CheckState::Failed)
            .collect())
    }

    /// The base branch's head, from its combined status, which names the
    /// commit it was read on.
    fn merged_pr(
        &self,
        repo: &str,
        commit: &CommitSha,
        pr: Option<PrNumber>,
    ) -> Result<Option<crate::ports::github::PrText>, PortError> {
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

    fn workflow_runs(
        &self,
        repo: &str,
        workflow: &str,
        branch: &str,
    ) -> Result<Vec<super::WorkflowRun>, PortError> {
        #[derive(Deserialize)]
        struct Listed {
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
        #[derive(Deserialize)]
        struct Runs {
            workflow_runs: Vec<Listed>,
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
                        ("per_page", &super::WORKFLOW_RUNS.to_string()),
                    ])
                ),
                None,
            )?
            .expect_ok(&what)?
            .json(&what)?;
        runs.workflow_runs
            .into_iter()
            .map(|run| {
                let created_at = crate::store::parse_stamp(&run.created_at).ok_or_else(|| {
                    failed(format!("{what}: run {} has no creation time", run.id))
                })?;
                Ok(super::WorkflowRun {
                    id: run.id,
                    attempt: run.run_attempt.unwrap_or(1),
                    event: run.event,
                    branch: run.head_branch.unwrap_or_default(),
                    status: run.status,
                    conclusion: run.conclusion,
                    created_at,
                    url: run.html_url,
                })
            })
            .collect()
    }

    fn run_jobs(&self, repo: &str, run: RunAttempt) -> Result<Vec<super::RunJob>, PortError> {
        Ok(self
            .jobs(repo, run.run, run.attempt)?
            .into_iter()
            .map(|job| super::RunJob {
                name: job.name,
                conclusion: job.conclusion,
            })
            .collect())
    }

    fn set_ticket(&self, ticket: Option<TicketId>) {
        self.ticket.set(ticket);
    }

    fn held_tokens(&self) -> Vec<String> {
        self.cache.held(self.clock.now())
    }
}

#[cfg(test)]
mod base_run_tests {
    use super::*;

    fn run(sha: &str, status: &str, conclusion: Option<&str>, updated_at: &str) -> BaseRun {
        BaseRun {
            head_sha: sha.to_string(),
            status: status.to_string(),
            conclusion: conclusion.map(str::to_string),
            updated_at: updated_at.to_string(),
        }
    }

    /// move.md section 4a: a run counts by when it finished, not when it was
    /// created; cancelled, skipped and unfinished runs do not count, and
    /// several runs of one commit count once.
    #[test]
    fn runs_count_by_finish_time_once_a_commit() {
        let since = crate::store::parse_stamp("2026-12-01T10:00:30Z").unwrap();
        let runs = [
            // Created before the hold, finished after it.
            run("a", "completed", Some("success"), "2026-12-01T10:05:00Z"),
            // Finished in the hold's first minute, after it.
            run("b", "completed", Some("failure"), "2026-12-01T10:00:45Z"),
            // Finished before the hold.
            run("c", "completed", Some("success"), "2026-12-01T10:00:29Z"),
            run("d", "completed", Some("cancelled"), "2026-12-01T11:00:00Z"),
            run("e", "completed", Some("skipped"), "2026-12-01T11:00:00Z"),
            run("f", "in_progress", None, "2026-12-01T11:00:00Z"),
            // Two workflows of commit a.
            run("a", "completed", Some("success"), "2026-12-01T10:06:00Z"),
        ];
        assert_eq!(commits_finished_since(&runs, since), 2);
        assert_eq!(commits_finished_since(&[], since), 0);
    }

    #[test]
    fn stamps_read_and_write_github_time() {
        let at = crate::store::parse_stamp("2026-12-01T10:00:30Z").unwrap();
        assert_eq!(crate::store::format_stamp(at), "2026-12-01T10:00:30Z");
        assert_eq!(crate::store::parse_stamp("2026-12-01T10:00Z"), None);
        assert_eq!(crate::store::parse_stamp("2026-12-01T10:00:61Z"), None);
        assert_eq!(crate::store::parse_stamp("2026-13-01T10:00:30Z"), None);
    }
}
