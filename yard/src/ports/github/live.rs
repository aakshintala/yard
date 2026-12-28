//! The GitHub adapter: the REST API, authenticated as a GitHub App.
//!
//! Two Apps act. The agents App opens and merges PRs and reads them; the
//! reviewer App only posts the review status, so a lane cannot approve itself.
//! Each request is passed to a logging hook, and an answer that says "rate
//! limited" is retried after the wait it gives, a bounded number of times.

mod artifact;
mod auth;
mod conditional;
pub(crate) use auth::check_key;
mod fix_runs;
pub use fix_runs::is_cancel_unconfirmed;
mod main_read;
mod port;
mod reads;
mod request;
use request::*;
mod wire;
use wire::*;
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
    BaseCi, Check, CheckState, CommentWrite, ExternalIssue, ExternalState, FailedLog, FailedRuns,
    FailedTestPattern, GitHub, Issue, IssueClose, IssueComment, IssueState, IssueWrite, JobFailure,
    Mergeable, NewIssue, OpenPr, PolledIssue, PrSnapshot, PrState, Rerun, Reruns, ReviewStatus,
    RunAttempt, Squash,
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
    /// No `[github]`: neither App has a key, and no request is sent.
    NotConnected,
}

impl std::fmt::Debug for TokenSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TokenSource::Key(app) => f.debug_tuple("Key").field(app).finish(),
            TokenSource::GhToken { login, .. } => {
                f.debug_struct("GhToken").field("login", login).finish()
            }
            TokenSource::NotConnected => f.write_str("NotConnected"),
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
    responses: conditional::Responses,
    /// Installation ids by App and repo; they do not change.
    installations: HashMap<(App, String), Installation>,
    tokens: HashMap<(App, String), Token>,
    /// Immutable Actions job metadata, bounded across all adapters.
    jobs: HashMap<(String, i64), (RunAttempt, Option<String>)>,
    /// Latest completed workflow results and hourly history scan, per base.
    main_runs: HashMap<(String, String), main_read::FinishedCache>,
    /// A finished main run's failed logs, by repo, run and attempt.
    run_logs: HashMap<(String, i64, u32), Vec<crate::ports::github::FailedLog>>,
    /// Tokens never used for a request again: those `yard gh-token` handed
    /// out, and those renewed or dropped from `tokens`. Text yard sends may
    /// still hold one, so each is held until it has expired, for
    /// [`GitHub::held_tokens`].
    scoped: Vec<Token>,
}

impl Caches {
    /// Hold `old`, taken out of `tokens`, until [`SCOPED_HELD`] after it was
    /// made, and let go of every held token past its time.
    fn retire(&mut self, old: Token, now: Timestamp) {
        self.responses.drop_token(&old.value);
        self.scoped.push(Token {
            value: old.value,
            // `renew_at` is `TOKEN_LIFE` after it was made.
            renew_at: old.renew_at.plus(SCOPED_HELD - TOKEN_LIFE),
        });
        self.scoped.retain(|held| now < held.renew_at);
    }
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

    /// Every cached token, and every scoped, renewed or dropped one still
    /// held at `now`: the values redaction must remove from any text.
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
    main_verdict_runs: super::main_run_cache::MainRunCache,
    main_state: super::main_state_cache::MainStateCache,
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
    rate_limit: Option<i64>,
    rate_reset: Option<i64>,
    rate_resource: Option<String>,
    result: Result<(Answer, Option<Duration>), PortError>,
}

/// An answer read in full.
#[derive(Clone)]
struct Answer {
    status: u16,
    body: String,
    /// The last page a paged listing's `link` header names, if it names one.
    last_page: Option<usize>,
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

/// A merge was sent and got no clear answer.
fn unknown(message: String) -> PortError {
    PortError::Unknown {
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

#[cfg(test)]
mod base_run_tests {
    use super::*;

    fn run(sha: &str, status: &str, conclusion: Option<&str>, updated_at: &str) -> BaseRun {
        BaseRun {
            head_sha: sha.to_string(),
            name: String::new(),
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
