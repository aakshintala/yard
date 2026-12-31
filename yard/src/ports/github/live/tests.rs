//! The adapter against the local stub. Answers are trimmed to the fields the
//! adapter reads, in the shapes GitHub's REST reference documents.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};
use rsa::RsaPrivateKey;
use rsa::pkcs1::{EncodeRsaPrivateKey, EncodeRsaPublicKey, LineEnding};
use serde_json::Value;

mod conditional;
mod import_comments;
mod issues;
mod job_cache;
mod limits;
mod main_read;
mod merges;
mod prs;
mod releases;
mod replay;
mod reruns;
mod steady_reads;
mod tokens;

use super::stub::{Reply, Stub, reply};
use super::*;
use crate::conductor::{Conductor, Outcome};
use crate::ports::clock::Clock;
use crate::ports::clock::fake::FakeClock;
use crate::ports::git::fake::FakeGit;
use crate::ports::github::TestPatterns;
use crate::ports::job_runner::fake::FakeJobRunner;
use crate::store::testing::store;
use crate::store::{NewTicket, Store, StoreError, TicketKind};
use crate::types::{IssueNumber, TicketId};

const REPO: &str = "example/widgets";
const AGENTS_APP: u64 = 101;
const REVIEWER_APP: u64 = 202;
const MARKER: &str = "<!-- yard:resolution t-1 -->";

/// A throwaway 2048-bit key made once per test run: (PKCS#1 PEM, public DER).
fn key() -> &'static (String, Vec<u8>) {
    static KEY: OnceLock<(String, Vec<u8>)> = OnceLock::new();
    KEY.get_or_init(|| {
        let key = RsaPrivateKey::new(&mut rsa::rand_core::OsRng, 2048).unwrap();
        let pem = key.to_pkcs1_pem(LineEnding::LF).unwrap().to_string();
        let public = key.to_public_key().to_pkcs1_der().unwrap().into_vec();
        (pem, public)
    })
}

/// The key written to a file of the test's own, as config names it. The file
/// goes when the guard drops, pass or fail: hold it while the key is read.
pub(crate) fn key_file(test: &str) -> KeyFile {
    key_file_with(test, |file| {
        std::io::Write::write_all(file, key().0.as_bytes())
    })
}

/// [`key_file`] with the write itself handed in, so a test can make it fail
/// part way.
fn key_file_with(
    test: &str,
    write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> KeyFile {
    key_file_at(
        crate::testing::temp_path(&format!("github-key-{test}.pem")),
        write,
    )
}

/// [`key_file_with`] at `path`, which a test that checks what is left there
/// names itself.
fn key_file_at(
    path: PathBuf,
    write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> KeyFile {
    // The guard first, so the path is owned before the write begins; a write
    // that fails part way removes its partial file before the test fails.
    let file = KeyFile(path);
    crate::ports::job_runner::fake::write_or_remove(&file.0, write).unwrap();
    file
}

/// A key write that fails part way, as on a full disk, fails the test and
/// leaves no partial key file behind.
#[test]
fn a_failed_key_write_leaves_no_partial_file() {
    let path = crate::testing::temp_path("github-key-failed.pem");
    let failed = std::panic::catch_unwind(|| {
        key_file_at(path.clone(), |file| {
            std::io::Write::write_all(file, b"-----BEGIN RSA PRIV")?;
            Err(std::io::Error::from_raw_os_error(libc::ENOSPC))
        })
    });
    assert!(failed.is_err(), "a failed write fails the test");
    assert!(!path.exists(), "{} was left", path.display());
}

/// A key file [`key_file`] wrote, removed on drop.
pub(crate) struct KeyFile(PathBuf);

impl std::ops::Deref for KeyFile {
    type Target = PathBuf;
    fn deref(&self) -> &PathBuf {
        &self.0
    }
}

impl AsRef<Path> for KeyFile {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

/// As the path's: a test writes `{key:?}` into a config as a quoted path.
impl std::fmt::Debug for KeyFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl Drop for KeyFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

struct Harness {
    code_host: LiveGitHub,
    store: Rc<Store>,
    clock: Arc<FakeClock>,
    slept: Rc<RefCell<Vec<Duration>>>,
    /// The Apps' key file, removed when the harness drops.
    key: KeyFile,
}

fn harness(stub: &Stub, test: &str) -> Harness {
    let (store, clock) = store();
    harness_on(stub, test, store, clock)
}

/// The adapter's config against `stub`, with `key_path` as both Apps' key.
fn live_config(stub: &Stub, key_path: PathBuf) -> LiveConfig {
    config_on(&stub.url, key_path)
}

fn config_on(api: &str, key_path: PathBuf) -> LiveConfig {
    LiveConfig {
        api: api.to_string(),
        base_branch: "main".to_string(),
        agents: TokenSource::Key(AppConfig {
            app_id: AGENTS_APP,
            key_path: Ok(key_path.clone()),
        }),
        reviewer: AppConfig {
            app_id: REVIEWER_APP,
            key_path: Ok(key_path),
        },
    }
}

/// A harness on `store` and its clock, for a test whose stub moves the clock.
fn harness_on(stub: &Stub, test: &str, store: Store, clock: Arc<FakeClock>) -> Harness {
    let store = Rc::new(store);
    let logger = store.clone();
    let slept = Rc::new(RefCell::new(Vec::new()));
    let sleeps = slept.clone();
    let key = key_file(test);
    let config = live_config(stub, key.to_path_buf());
    let github = LiveGitHub::new(
        config,
        clock.clone(),
        Box::new(move |call| logger.record_github_call(call)),
    )
    .with_sleep(Box::new(move |wait| sleeps.borrow_mut().push(wait)));
    Harness {
        code_host: github,
        store,
        clock,
        slept,
        key,
    }
}

fn installation() -> Reply {
    reply(
        "GET /repos/example/widgets/installation",
        200,
        r#"{"id": 42, "app_id": 101, "app_slug": "agents", "permissions": {"contents": "write"}, "account": {"login": "example"}}"#,
    )
}

fn token(n: u32) -> Reply {
    reply(
        "POST /app/installations/42/access_tokens",
        201,
        &format!(
            r#"{{"token": "tok-{n}", "expires_at": "2026-12-01T13:00:00Z", "permissions": {{"metadata": "read"}}}}"#
        ),
    )
}

fn pull(number: i64, state: &str, merged_at: &str, head: &str) -> String {
    format!(
        r#"{{"number": {number}, "state": "{state}", "merged_at": {merged_at},
            "head": {{"sha": "{head}", "ref": "yard/t-1"}}, "base": {{"ref": "main"}}}}"#
    )
}

/// Check runs of an App other than GitHub Actions, with ids 1, 2, ...
fn check_runs(runs: &[(&str, &str, &str)]) -> String {
    let runs: Vec<String> = runs
        .iter()
        .enumerate()
        .map(|(index, (name, status, conclusion))| {
            format!(
                r#"{{"id": {}, "name": "{name}", "status": "{status}", "conclusion": {conclusion},
                    "app": {{"slug": "other-ci"}}}}"#,
                index + 1
            )
        })
        .collect();
    format!(
        r#"{{"total_count": {}, "check_runs": [{}]}}"#,
        runs.len(),
        runs.join(",")
    )
}

fn statuses(statuses: &[(&str, &str)]) -> String {
    let statuses: Vec<String> = statuses
        .iter()
        .map(|(context, state)| format!(r#"{{"context": "{context}", "state": "{state}"}}"#))
        .collect();
    format!(
        r#"{{"state": "pending", "statuses": [{}]}}"#,
        statuses.join(",")
    )
}

/// The three answers one `fetch_pr` reads.
fn read(pull_json: String, runs: String, statuses_json: String) -> Vec<Reply> {
    vec![
        reply("GET /repos/example/widgets/pulls/7", 200, &pull_json),
        reply(
            "GET /repos/example/widgets/commits/c1/check-runs?per_page=100&page=1",
            200,
            &runs,
        ),
        reply(
            "GET /repos/example/widgets/commits/c1/status?per_page=100&page=1",
            200,
            &statuses_json,
        ),
    ]
}

fn open_pr_request() -> OpenPr {
    OpenPr {
        draft: false,
        labels: Vec::new(),
        repo: REPO.to_string(),
        branch: "yard/t-1".to_string(),
        head: CommitSha("c1".to_string()),
        title: "t-1: widgets".to_string(),
        body: "Closes t-1".to_string(),
    }
}

fn check(name: &str, state: CheckState) -> Check {
    Check {
        name: name.to_string(),
        state,
        run: None,
        queued: false,
        platform: None,
        conclusion: state.conclusion(),
    }
}

/// The claims of a JWT sent as `Bearer <jwt>`, after checking its signature
/// against the test key.
fn jwt_claims(authorization: &str) -> Value {
    let jwt = authorization.strip_prefix("Bearer ").unwrap();
    let (signed, signature) = jwt.rsplit_once('.').unwrap();
    UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, &key().1)
        .verify(
            signed.as_bytes(),
            &URL_SAFE_NO_PAD.decode(signature).unwrap(),
        )
        .unwrap();
    let claims = signed.split('.').nth(1).unwrap();
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(claims).unwrap()).unwrap()
}

/// The status on a head says whether a review passed it or none was asked
/// for (repo-policy.md, section 1).
#[test]
fn the_review_status_says_what_it_stands_on() {
    let status = "POST /repos/example/widgets/statuses/c1";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(status, 201, "{}"),
        reply(status, 201, "{}"),
    ]);
    let h = harness(&stub, "review-status");
    let commit = CommitSha("c1".to_string());

    for asked in [ReviewStatus::Approved, ReviewStatus::NotAsked] {
        h.code_host.post_status(REPO, &commit, asked).unwrap();
    }

    let said: Vec<Value> = (stub.sent()[2..].iter())
        .map(|call| serde_json::from_str(&call.body).unwrap())
        .collect();
    let says = |text: &str| serde_json::json!({"state": "success", "context": "yard/review", "description": text});
    assert_eq!(
        said,
        [
            says("Approved by the yard review"),
            says("This repo's rules ask for no review"),
        ]
    );
}

#[test]
fn a_token_is_made_once_and_renewed_before_its_hour_ends() {
    let status = "POST /repos/example/widgets/statuses/c1";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(status, 201, "{}"),
        reply(status, 201, "{}"),
        token(2),
        reply(status, 201, "{}"),
    ]);
    let h = harness(&stub, "renewal");
    let commit = CommitSha("c1".to_string());

    h.code_host
        .post_status(REPO, &commit, ReviewStatus::Approved)
        .unwrap();
    h.clock.advance(Duration::from_secs(30 * 60));
    h.code_host
        .post_status(REPO, &commit, ReviewStatus::Approved)
        .unwrap();
    h.clock.advance(Duration::from_secs(21 * 60));
    h.code_host
        .post_status(REPO, &commit, ReviewStatus::Approved)
        .unwrap();

    let sent = stub.sent();
    assert_eq!(sent.len(), 6, "{:?}", stub.lines());
    for jwt_call in [0, 1, 4] {
        let claims = jwt_claims(&sent[jwt_call].authorization);
        assert_eq!(claims["iss"], REVIEWER_APP.to_string());
    }
    let tokens: Vec<&str> = [2, 3, 5]
        .iter()
        .map(|call| sent[*call].authorization.as_str())
        .collect();
    assert_eq!(tokens, ["Bearer tok-1", "Bearer tok-1", "Bearer tok-2"]);
    let token_request: Value = serde_json::from_str(&sent[1].body).unwrap();
    assert_eq!(
        token_request["repositories"],
        serde_json::json!(["widgets"])
    );
    let posted: Value = serde_json::from_str(&sent[2].body).unwrap();
    assert_eq!(posted["context"], REVIEW_CONTEXT);
    assert_eq!(posted["state"], "success");
    let calls = h.store.github_calls(Timestamp(0)).unwrap();
    assert!(calls.iter().all(|(_, call)| call.app == "reviewer"));
}

/// A clock that takes the key file away when it is read. A key read after the
/// time is taken finds no file.
struct ClockThatRemovesTheKey {
    now: Timestamp,
    key: PathBuf,
}

impl Clock for ClockThatRemovesTheKey {
    fn now(&self) -> Timestamp {
        std::fs::remove_file(&self.key).unwrap();
        self.now
    }
}

#[test]
fn the_jwt_is_signed_with_the_time_taken_after_the_key_is_read() {
    let key = key_file("signed-after-read");
    let clock = ClockThatRemovesTheKey {
        now: Timestamp(1_000_000_000),
        key: key.clone(),
    };
    let jwt = auth::jwt("agents", AGENTS_APP, &key, &clock).unwrap();
    let claims = jwt_claims(&format!("Bearer {jwt}"));
    assert_eq!(claims["iat"], 1_000_000 - 60);
    assert_eq!(claims["exp"], 1_000_000 + 540);
}

#[test]
fn a_401_on_a_jwt_call_is_retried_once_with_a_fresh_jwt() {
    let status = "POST /repos/example/widgets/statuses/c1";
    // The clock moves ten seconds between the refused JWT and its retry, as a
    // slow key read or a slow answer would move it.
    let (store, clock) = store();
    let moved = clock.clone();
    let stub = Stub::start(vec![
        reply(
            "GET /repos/example/widgets/installation",
            401,
            r#"{"message": "A JSON web token could not be decoded"}"#,
        )
        .before_send(move || moved.advance(Duration::from_secs(10))),
        installation(),
        token(1),
        reply(status, 201, "{}"),
    ]);
    let h = harness_on(&stub, "jwt-401", store, clock);
    let commit = CommitSha("c1".to_string());

    h.code_host
        .post_status(REPO, &commit, ReviewStatus::Approved)
        .unwrap();

    let sent = stub.sent();
    assert_eq!(sent.len(), 4, "{:?}", stub.lines());
    // Times in seconds: the store's clock starts at 1 s, and the retry comes
    // at 11 s. Each claim is 60 s before `iat` and 540 s after it.
    let refused = jwt_claims(&sent[0].authorization);
    assert_eq!(refused["iss"], REVIEWER_APP.to_string());
    assert_eq!(refused["iat"], 1 - 60);
    for retried in [1, 2] {
        let claims = jwt_claims(&sent[retried].authorization);
        assert_eq!(claims["iss"], REVIEWER_APP.to_string());
        assert_eq!(claims["iat"], 11 - 60, "call {retried}");
        assert_eq!(claims["exp"], 11 + 540, "call {retried}");
    }
    assert_eq!(sent[3].authorization, "Bearer tok-1");
}

#[test]
fn a_401_whose_body_cannot_be_read_is_retried_with_a_fresh_jwt() {
    let status = "POST /repos/example/widgets/statuses/c1";
    let stub = Stub::start(vec![
        reply("GET /repos/example/widgets/installation", 401, "").cut(),
        installation(),
        token(1),
        reply(status, 201, "{}"),
    ]);
    let h = harness(&stub, "jwt-401-cut");
    let commit = CommitSha("c1".to_string());

    h.code_host
        .post_status(REPO, &commit, ReviewStatus::Approved)
        .unwrap();

    assert_eq!(stub.sent().len(), 4, "{:?}", stub.lines());
}

#[test]
fn a_401_on_a_cached_token_whose_body_cannot_be_read_is_retried_with_a_new_token() {
    let status = "POST /repos/example/widgets/statuses/c1";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(status, 401, "").cut(),
        token(2),
        reply(status, 201, "{}"),
    ]);
    let h = harness(&stub, "token-401-cut");
    let commit = CommitSha("c1".to_string());

    h.code_host
        .post_status(REPO, &commit, ReviewStatus::Approved)
        .unwrap();

    let sent = stub.sent();
    assert_eq!(sent.len(), 5, "{:?}", stub.lines());
    assert_eq!(sent[4].authorization, "Bearer tok-2");
}

#[test]
fn a_jwt_refused_twice_fails_the_call() {
    let stub = Stub::start(vec![
        reply(
            "GET /repos/example/widgets/installation",
            401,
            r#"{"message": "A JSON web token could not be decoded"}"#,
        ),
        reply(
            "GET /repos/example/widgets/installation",
            401,
            r#"{"message": "A JSON web token could not be decoded"}"#,
        ),
    ]);
    let h = harness(&stub, "jwt-401-twice");
    let commit = CommitSha("c1".to_string());

    let err = h
        .code_host
        .post_status(REPO, &commit, ReviewStatus::Approved)
        .unwrap_err();

    assert!(format!("{err:?}").contains("401"), "{err:?}");
    assert_eq!(stub.sent().len(), 2, "{:?}", stub.lines());
}

#[test]
fn a_401_on_a_cached_token_is_retried_once_with_a_new_token() {
    let status = "POST /repos/example/widgets/statuses/c1";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(status, 401, r#"{"message": "Bad credentials"}"#),
        token(2),
        reply(status, 201, "{}"),
    ]);
    let h = harness(&stub, "token-401");
    let commit = CommitSha("c1".to_string());

    h.code_host
        .post_status(REPO, &commit, ReviewStatus::Approved)
        .unwrap();

    let sent = stub.sent();
    assert_eq!(sent.len(), 5, "{:?}", stub.lines());
    assert_eq!(sent[1].line, "POST /app/installations/42/access_tokens");
    assert_eq!(sent[2].authorization, "Bearer tok-1");
    assert_eq!(sent[3].line, "POST /app/installations/42/access_tokens");
    assert_eq!(sent[4].authorization, "Bearer tok-2");
}

#[test]
fn a_second_401_on_a_cached_token_fails_the_call() {
    let status = "POST /repos/example/widgets/statuses/c1";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(status, 401, r#"{"message": "Bad credentials"}"#),
        token(2),
        reply(status, 401, r#"{"message": "Bad credentials"}"#),
    ]);
    let h = harness(&stub, "token-401-twice");
    let commit = CommitSha("c1".to_string());

    let err = h
        .code_host
        .post_status(REPO, &commit, ReviewStatus::Approved)
        .unwrap_err();

    assert!(format!("{err:?}").contains("401"), "{err:?}");
    assert_eq!(stub.sent().len(), 5, "{:?}", stub.lines());
}
