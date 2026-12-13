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

mod replay;

use super::stub::{Reply, Stub, reply};
use super::*;
use crate::conductor::{Conductor, Config, Outcome};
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
    github: LiveGitHub,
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
        github,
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
        r#"{"id": 42, "app_id": 101, "app_slug": "agents", "account": {"login": "example"}}"#,
    )
}

fn token(n: u32) -> Reply {
    reply(
        "POST /app/installations/42/access_tokens",
        201,
        &format!(r#"{{"token": "tok-{n}", "expires_at": "2026-12-01T13:00:00Z"}}"#),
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

    h.github
        .post_status(REPO, &commit, ReviewStatus::Approved)
        .unwrap();
    h.clock.advance(Duration::from_secs(30 * 60));
    h.github
        .post_status(REPO, &commit, ReviewStatus::Approved)
        .unwrap();
    h.clock.advance(Duration::from_secs(21 * 60));
    h.github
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

    h.github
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

    h.github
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

    h.github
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
        .github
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

    h.github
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
        .github
        .post_status(REPO, &commit, ReviewStatus::Approved)
        .unwrap_err();

    assert!(format!("{err:?}").contains("401"), "{err:?}");
    assert_eq!(stub.sent().len(), 5, "{:?}", stub.lines());
}

#[test]
fn open_pr_returns_the_branch_s_open_pr_and_sets_its_body() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            "GET /repos/example/widgets/pulls?state=open&head=example%3Ayard%2Ft-1",
            200,
            &format!("[{}]", pull(7, "open", "null", "c1")),
        ),
        reply("PATCH /repos/example/widgets/pulls/7", 200, "{}"),
    ]);
    let h = harness(&stub, "existing");

    assert_eq!(h.github.open_pr(&open_pr_request()).unwrap(), PrNumber(7));
    // It opens nothing, and sets the request's body on the PR it found.
    assert_eq!(stub.sent().len(), 4);
    assert_eq!(stub.sent()[3].line, "PATCH /repos/example/widgets/pulls/7");
    assert!(stub.sent()[3].body.contains(&open_pr_request().body));
    let sent: Value = serde_json::from_str(&stub.sent()[3].body).unwrap();
    assert_eq!(sent["title"], open_pr_request().title);
    assert_eq!(jwt_claims(&stub.sent()[0].authorization)["iss"], "101");
}

#[test]
fn merged_pr_reads_the_title_and_body_of_the_pr_by_number_or_by_commit() {
    let sha = "0123456789abcdef0123456789abcdef01234567";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            "GET /repos/example/widgets/pulls/7",
            200,
            r#"{"title": "Faster delegate", "body": "Why.\n\n## For running work\nRestart."}"#,
        ),
        reply(
            &format!("GET /repos/example/widgets/commits/{sha}/pulls"),
            200,
            r#"[{"title": "Closed, not merged", "body": null, "merged_at": null},
                {"title": "Merged", "body": null, "merged_at": "2026-12-01T00:00:00Z"}]"#,
        ),
        reply(
            &format!("GET /repos/example/widgets/commits/{sha}/pulls"),
            200,
            "[]",
        ),
    ]);
    let h = harness(&stub, "merged-pr");
    let commit = CommitSha(sha.to_string());

    let by_number = h
        .github
        .merged_pr(REPO, &commit, Some(PrNumber(7)))
        .unwrap();
    assert_eq!(
        by_number.map(|text| (text.title, text.body)),
        Some((
            "Faster delegate".to_string(),
            "Why.\n\n## For running work\nRestart.".to_string()
        ))
    );
    let by_commit = h.github.merged_pr(REPO, &commit, None).unwrap().unwrap();
    assert_eq!(
        (by_commit.title.as_str(), by_commit.body.as_str()),
        ("Merged", "")
    );
    assert_eq!(h.github.merged_pr(REPO, &commit, None).unwrap(), None);
}

#[test]
fn set_pr_title_patches_the_pull_with_the_title() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply("PATCH /repos/example/widgets/pulls/7", 200, "{}"),
    ]);
    let h = harness(&stub, "set-title");

    h.github
        .set_pr_title(REPO, PrNumber(7), "A new title")
        .unwrap();
    let sent = &stub.sent()[2];
    assert_eq!(sent.line, "PATCH /repos/example/widgets/pulls/7");
    let body: Value = serde_json::from_str(&sent.body).unwrap();
    assert_eq!(body["title"], "A new title");
}

#[test]
fn open_pr_opens_a_pr_against_the_base_branch_when_there_is_none() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            "GET /repos/example/widgets/pulls?state=open&head=example%3Ayard%2Ft-1",
            200,
            "[]",
        ),
        reply(
            "POST /repos/example/widgets/pulls",
            201,
            &pull(8, "open", "null", "c1"),
        ),
    ]);
    let h = harness(&stub, "new-pr");

    assert_eq!(h.github.open_pr(&open_pr_request()).unwrap(), PrNumber(8));
    let created: Value = serde_json::from_str(&stub.sent()[3].body).unwrap();
    assert_eq!(created["head"], "yard/t-1");
    assert_eq!(created["base"], "main");
    assert_eq!(created["title"], "t-1: widgets");
}

#[test]
fn fetch_pr_reads_the_head_the_state_and_both_kinds_of_check() {
    let mut script = vec![installation(), token(1)];
    script.extend(read(
        pull(7, "open", "null", "c1"),
        check_runs(&[
            ("build", "completed", r#""success""#),
            ("test", "in_progress", "null"),
            ("docs", "completed", r#""skipped""#),
        ]),
        statuses(&[("lint", "failure"), ("deploy", "pending")]),
    ));
    let merged = pull(7, "closed", r#""2026-12-01T12:00:00Z""#, "c1").replacen(
        '{',
        r#"{"merge_commit_sha": "m1", "#,
        1,
    );
    script.extend(read(
        merged,
        check_runs(&[("build", "completed", r#""timed_out""#)]),
        statuses(&[]),
    ));
    script.extend(read(
        pull(7, "closed", "null", "c1"),
        check_runs(&[]),
        statuses(&[]),
    ));
    let stub = Stub::start(script);
    let h = harness(&stub, "fetch");

    let open = h.github.fetch_pr(REPO, PrNumber(7)).unwrap();
    assert_eq!(
        open,
        PrSnapshot {
            head: CommitSha("c1".to_string()),
            state: PrState::Open,
            checks: vec![
                check("build", CheckState::Passed),
                check("test", CheckState::Pending),
                // A skipped check run passes, and keeps its conclusion.
                Check {
                    conclusion: Some("skipped".to_string()),
                    ..check("docs", CheckState::Passed)
                },
                // A status has no conclusion: it never proves a fix.
                Check {
                    conclusion: None,
                    ..check("lint", CheckState::Failed)
                },
                check("deploy", CheckState::Pending),
            ],
            mergeable: Mergeable::Unknown,
            merge_commit: None,
            behind: false,
            draft: false,
        }
    );
    let merged = h.github.fetch_pr(REPO, PrNumber(7)).unwrap();
    assert_eq!(merged.state, PrState::Merged);
    assert_eq!(
        merged.checks,
        [Check {
            conclusion: Some("timed_out".to_string()),
            ..check("build", CheckState::Failed)
        }]
    );
    assert_eq!(merged.merge_commit, Some(CommitSha("m1".to_string())));
    let closed = h.github.fetch_pr(REPO, PrNumber(7)).unwrap();
    assert_eq!(closed.state, PrState::Closed);
    assert_eq!(closed.merge_commit, None);
}

#[test]
fn fetch_pr_reads_the_mergeable_state_and_a_dirty_merge_state_as_a_conflict() {
    let mergeable =
        |fields: &str| pull(7, "open", "null", "c1").replacen('{', &format!("{{{fields}, "), 1);
    let cases = [
        (r#""mergeable": false"#, Mergeable::Conflicting),
        (r#""mergeable": null"#, Mergeable::Unknown),
        (r#""mergeable": true"#, Mergeable::Mergeable),
        (
            r#""mergeable": null, "mergeable_state": "dirty""#,
            Mergeable::Conflicting,
        ),
    ];
    let mut script = vec![installation(), token(1)];
    for (fields, _) in cases {
        script.extend(read(mergeable(fields), check_runs(&[]), statuses(&[])));
    }
    let stub = Stub::start(script);
    let h = harness(&stub, "mergeable");

    let seen: Vec<Mergeable> = cases
        .iter()
        .map(|_| h.github.fetch_pr(REPO, PrNumber(7)).unwrap().mergeable)
        .collect();
    let wanted: Vec<Mergeable> = cases.iter().map(|(_, state)| *state).collect();
    assert_eq!(seen, wanted);
}

#[test]
fn merge_squashes_at_the_head_and_tells_a_moved_head_from_an_unmergeable_pr() {
    let merge = "PUT /repos/example/widgets/pulls/7/merge";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            merge,
            409,
            r#"{"message": "Head branch was modified. Review and try the merge again."}"#,
        ),
        reply(
            merge,
            405,
            r#"{"message": "Pull Request is not mergeable"}"#,
        ),
        reply(
            merge,
            200,
            r#"{"sha": "m1", "merged": true, "message": "Pull Request successfully merged"}"#,
        ),
    ]);
    let h = harness(&stub, "merge");
    let head = CommitSha("c1".to_string());
    let squash = Squash {
        title: "Widgets fit (#7)".to_string(),
        message: "Closes #3".to_string(),
    };

    let moved = h
        .github
        .merge(REPO, PrNumber(7), &head, &squash)
        .unwrap_err();
    assert!(matches!(moved, PortError::HeadMoved { .. }), "{moved}");
    let blocked = h
        .github
        .merge(REPO, PrNumber(7), &head, &squash)
        .unwrap_err();
    assert!(
        matches!(blocked, PortError::NotMergeable { .. }),
        "{blocked}"
    );
    assert_eq!(
        h.github.merge(REPO, PrNumber(7), &head, &squash).unwrap(),
        CommitSha("m1".to_string())
    );
    let sent: Value = serde_json::from_str(&stub.sent()[2].body).unwrap();
    assert_eq!(sent["sha"], "c1");
    assert_eq!(sent["merge_method"], "squash");
    assert_eq!(sent["commit_title"], "Widgets fit (#7)");
    assert_eq!(sent["commit_message"], "Closes #3");
}

const MARKER: &str = "<!-- yard:resolution t-1 -->";

#[test]
fn a_resolution_is_posted_with_its_marker_when_no_comment_carries_it() {
    let comments = "GET /repos/example/widgets/issues/9/comments?per_page=100&page=1";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            comments,
            200,
            r#"[{"id": 1, "body": "an outside comment"}, {"id": 2, "body": null}]"#,
        ),
        reply(
            "POST /repos/example/widgets/issues/9/comments",
            201,
            r#"{"id": 3}"#,
        ),
    ]);
    let h = harness(&stub, "post-resolution");
    h.github
        .post_resolution(REPO, IssueNumber(9), MARKER, "Resolved by #7.")
        .unwrap();
    let sent: Value = serde_json::from_str(&stub.sent()[3].body).unwrap();
    assert_eq!(sent["body"], format!("{MARKER}\n\nResolved by #7."));
}

#[test]
fn a_resolution_already_posted_on_a_later_page_is_not_posted_again() {
    let page =
        |n: u32| format!("GET /repos/example/widgets/issues/9/comments?per_page=100&page={n}");
    let full: Vec<String> = (0..100)
        .map(|n| format!(r#"{{"id": {n}, "body": "comment {n}"}}"#))
        .collect();
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(&page(1), 200, &format!("[{}]", full.join(","))),
        reply(
            &page(2),
            200,
            &serde_json::json!([{
                "id": 100,
                "user": { "login": "agents[bot]" },
                "body": format!("{MARKER}\n\nResolved.")
            }])
            .to_string(),
        ),
    ]);
    let h = harness(&stub, "post-resolution-again");
    h.github
        .post_resolution(REPO, IssueNumber(9), MARKER, "Resolved.")
        .unwrap();
    assert_eq!(stub.lines().len(), 4, "{:?}", stub.lines());
}

/// A marker anyone can write: the App's login is the only proof of who posted.
#[test]
fn a_forged_or_quoted_marker_does_not_suppress_the_note() {
    let comments = "GET /repos/example/widgets/issues/9/comments?per_page=100&page=1";
    let forged = serde_json::json!([
        // An outsider's comment that is exactly the marked note.
        { "id": 1, "user": { "login": "outsider" }, "body": format!("{MARKER}\n\nResolved.") },
        // The marker quoted inside a reply, by the outsider and by the App.
        { "id": 2, "user": { "login": "outsider" }, "body": format!("> {MARKER}\n\nno") },
        { "id": 3, "user": { "login": "agents[bot]" }, "body": format!("see\n{MARKER}") },
        // The reviewer App is not the agents App.
        { "id": 4, "user": { "login": "reviewer[bot]" }, "body": format!("{MARKER}\n\nx") },
        { "id": 5, "user": null, "body": MARKER },
    ]);
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(comments, 200, &forged.to_string()),
        reply(
            "POST /repos/example/widgets/issues/9/comments",
            201,
            r#"{"id": 6}"#,
        ),
    ]);
    let h = harness(&stub, "forged-marker");
    h.github
        .post_resolution(REPO, IssueNumber(9), MARKER, "Resolved by #7.")
        .unwrap();
    assert_eq!(stub.lines().len(), 4, "{:?}", stub.lines());
}

#[test]
fn close_pr_comments_with_its_marker_then_closes_the_pr() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            "GET /repos/example/widgets/issues/7/comments?per_page=100&page=1",
            200,
            "[]",
        ),
        reply(
            "POST /repos/example/widgets/issues/7/comments",
            201,
            r#"{"id": 3}"#,
        ),
        reply(
            "PATCH /repos/example/widgets/pulls/7",
            200,
            r#"{"number": 7, "state": "closed"}"#,
        ),
    ]);
    let h = harness(&stub, "close-pr");
    h.github
        .close_pr(
            REPO,
            PrNumber(7),
            "<!-- yard:pr-closed t-1 -->",
            "Closed without a merge: split.",
        )
        .unwrap();
    let comment: Value = serde_json::from_str(&stub.sent()[3].body).unwrap();
    assert_eq!(
        comment["body"],
        "<!-- yard:pr-closed t-1 -->\n\nClosed without a merge: split."
    );
    let closed: Value = serde_json::from_str(&stub.sent()[4].body).unwrap();
    assert_eq!(closed, serde_json::json!({"state": "closed"}));
}

#[test]
fn close_issue_patches_the_state_and_its_reason() {
    let close = "PATCH /repos/example/widgets/issues/9";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(close, 200, r#"{"number": 9, "state": "closed"}"#),
        reply(close, 200, r#"{"number": 9, "state": "closed"}"#),
        reply(
            close,
            403,
            r#"{"message": "Resource not accessible by integration"}"#,
        ),
    ]);
    let h = harness(&stub, "close-issue");
    h.github
        .close_issue(REPO, IssueNumber(9), IssueClose::Completed)
        .unwrap();
    h.github
        .close_issue(REPO, IssueNumber(9), IssueClose::NotPlanned)
        .unwrap();
    let error = h
        .github
        .close_issue(REPO, IssueNumber(9), IssueClose::Completed)
        .unwrap_err();
    assert!(error.to_string().contains("403"), "{error}");
    let sent: Vec<Value> = stub.sent()[2..4]
        .iter()
        .map(|sent| serde_json::from_str(&sent.body).unwrap())
        .collect();
    assert_eq!(
        sent[0],
        serde_json::json!({"state": "closed", "state_reason": "completed"})
    );
    assert_eq!(sent[1]["state_reason"], "not_planned");
}

#[test]
fn a_rate_limited_answer_is_retried_after_the_wait_it_gives() {
    let get = "GET /repos/example/widgets/pulls/7";
    let mut script = vec![
        installation(),
        token(1),
        reply(
            get,
            403,
            r#"{"message": "You have exceeded a secondary rate limit."}"#,
        )
        .header("retry-after", "7"),
        reply(get, 429, r#"{"message": "Too many requests"}"#).header("retry-after", "20"),
        // The fake clock reads 1 s; the window resets at 31 s.
        reply(get, 403, r#"{"message": "API rate limit exceeded"}"#)
            .header("x-ratelimit-remaining", "0")
            .header("x-ratelimit-reset", "31"),
    ];
    script.extend(read(
        pull(7, "open", "null", "c1"),
        check_runs(&[("build", "completed", r#""success""#)]),
        statuses(&[]),
    ));
    let answered = script.remove(5).header("x-ratelimit-remaining", "4990");
    script.insert(5, answered);
    let stub = Stub::start(script);
    let h = harness(&stub, "retry");

    let read = h.github.fetch_pr(REPO, PrNumber(7)).unwrap();
    assert_eq!(read.checks, [check("build", CheckState::Passed)]);
    assert_eq!(
        *h.slept.borrow(),
        [
            Duration::from_secs(7),
            Duration::from_secs(20),
            Duration::from_secs(31),
        ]
    );
    let logged: Vec<(Option<u16>, Option<i64>)> = h
        .store
        .github_calls(Timestamp(0))
        .unwrap()
        .into_iter()
        .map(|(_, call)| (call.status, call.remaining))
        .collect();
    assert_eq!(
        logged,
        [
            (Some(200), None),
            (Some(201), None),
            (Some(403), None),
            (Some(429), None),
            (Some(403), Some(0)),
            (Some(200), Some(4990)),
            (Some(200), None),
            (Some(200), None),
        ]
    );
}

#[test]
fn a_secondary_rate_limit_with_no_wait_given_is_waited_out_for_a_minute() {
    let get = "GET /repos/example/widgets/pulls/7";
    let limited = || {
        reply(
            get,
            403,
            r#"{"message": "You have exceeded a secondary rate limit"}"#,
        )
    };
    let stub = Stub::start(vec![installation(), token(1), limited(), limited()]);
    let h = harness(&stub, "secondary");

    let error = h.github.fetch_pr(REPO, PrNumber(7)).unwrap_err();
    // One wait of GitHub's minimum, then the repeat goes to the conductor.
    assert_eq!(*h.slept.borrow(), [Duration::from_secs(60)]);
    assert!(
        matches!(error, PortError::RateLimited { wait, .. } if wait >= Duration::from_secs(60)),
        "{error}"
    );
}

const DRAFT_PULL: &str = r#"{"number": 7, "state": "open", "merged_at": null, "draft": true,
    "node_id": "PR_7", "head": {"sha": "c1", "ref": "yard/t-1"}, "base": {"ref": "main"}}"#;

fn graphql_limited() -> Reply {
    reply(
        "POST /graphql",
        200,
        r#"{"errors": [{"type": "RATE_LIMITED", "message": "API rate limit exceeded for user ID 1."}]}"#,
    )
}

#[test]
fn a_graphql_rate_limit_answered_with_200_is_waited_out_and_retried() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply("GET /repos/example/widgets/pulls/7", 200, DRAFT_PULL),
        graphql_limited().header("retry-after", "9"),
        reply(
            "POST /graphql",
            200,
            r#"{"data": {"markPullRequestReadyForReview": {"pullRequest": {"isDraft": false}}}}"#,
        ),
    ]);
    let h = harness(&stub, "graphql-limit");

    h.github.mark_ready(REPO, PrNumber(7)).unwrap();
    assert_eq!(*h.slept.borrow(), [Duration::from_secs(9)]);
}

#[test]
fn a_graphql_rate_limit_that_outlasts_the_retries_is_a_rate_limit_not_a_failure() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply("GET /repos/example/widgets/pulls/7", 200, DRAFT_PULL),
        // No headers: GitHub's minimum, then the repeat goes to the conductor.
        graphql_limited(),
        graphql_limited(),
    ]);
    let h = harness(&stub, "graphql-limit-twice");

    let error = h.github.mark_ready(REPO, PrNumber(7)).unwrap_err();
    assert_eq!(*h.slept.borrow(), [Duration::from_secs(60)]);
    assert!(
        matches!(&error, PortError::RateLimited { message, .. }
            if message.contains("200") && message.contains("API rate limit exceeded")),
        "{error}"
    );
}

#[test]
fn a_graphql_refusal_that_is_no_rate_limit_is_a_failure() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply("GET /repos/example/widgets/pulls/7", 200, DRAFT_PULL),
        reply(
            "POST /graphql",
            200,
            r#"{"errors": [{"type": "FORBIDDEN", "message": "Resource not accessible by integration"}]}"#,
        ),
    ]);
    let h = harness(&stub, "graphql-refused");

    let error = h.github.mark_ready(REPO, PrNumber(7)).unwrap_err();
    assert!(matches!(error, PortError::Failed { .. }), "{error}");
    assert!(error.to_string().contains("not accessible"), "{error}");
    assert!(h.slept.borrow().is_empty());
}

#[test]
fn the_read_of_a_pr_shows_whether_it_is_a_draft() {
    let mut script = vec![installation(), token(1)];
    script.extend(read(DRAFT_PULL.to_string(), check_runs(&[]), statuses(&[])));
    script.extend(read(
        pull(7, "open", "null", "c1"),
        check_runs(&[]),
        statuses(&[]),
    ));
    let stub = Stub::start(script);
    let h = harness(&stub, "draft-read");
    assert!(h.github.fetch_pr(REPO, PrNumber(7)).unwrap().draft);
    assert!(!h.github.fetch_pr(REPO, PrNumber(7)).unwrap().draft);
}

#[test]
fn retries_stop_after_a_bound_and_a_plain_403_is_not_retried() {
    let get = "GET /repos/example/widgets/pulls/7";
    let mut script = vec![installation(), token(1)];
    for _ in 0..4 {
        script.push(
            reply(get, 429, r#"{"message": "Too many requests"}"#).header("retry-after", "5"),
        );
    }
    script.push(reply(
        get,
        403,
        r#"{"message": "Resource not accessible by integration"}"#,
    ));
    let stub = Stub::start(script);
    let h = harness(&stub, "bound");

    let limited = h.github.fetch_pr(REPO, PrNumber(7)).unwrap_err();
    assert!(limited.to_string().contains("rate limited"), "{limited}");
    assert_eq!(h.slept.borrow().len(), 3);
    let forbidden = h.github.fetch_pr(REPO, PrNumber(7)).unwrap_err();
    assert!(
        forbidden.to_string().contains("not accessible"),
        "{forbidden}"
    );
    assert_eq!(h.slept.borrow().len(), 3);
    assert_eq!(stub.sent().len(), 7);
}

/// `count` passing check runs, `n0`, `n1`, ...
fn many_runs(count: usize) -> String {
    let names: Vec<String> = (0..count).map(|n| format!("n{n}")).collect();
    let runs: Vec<(&str, &str, &str)> = names
        .iter()
        .map(|name| (name.as_str(), "completed", r#""success""#))
        .collect();
    check_runs(&runs)
}

/// `count` passing commit statuses.
fn many_statuses(count: usize) -> String {
    let names: Vec<String> = (0..count).map(|n| format!("s{n}")).collect();
    let all: Vec<(&str, &str)> = names
        .iter()
        .map(|name| (name.as_str(), "success"))
        .collect();
    statuses(&all)
}

#[test]
fn a_failed_check_or_status_on_a_later_page_is_not_missed() {
    let base = "GET /repos/example/widgets/commits/c1";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            "GET /repos/example/widgets/pulls/7",
            200,
            &pull(7, "open", "null", "c1"),
        ),
        reply(
            &format!("{base}/check-runs?per_page=100&page=1"),
            200,
            &many_runs(100),
        ),
        reply(
            &format!("{base}/check-runs?per_page=100&page=2"),
            200,
            &check_runs(&[("late", "completed", r#""failure""#)]),
        ),
        reply(
            &format!("{base}/status?per_page=100&page=1"),
            200,
            &many_statuses(100),
        ),
        reply(
            &format!("{base}/status?per_page=100&page=2"),
            200,
            &statuses(&[("late-status", "error")]),
        ),
    ]);
    let h = harness(&stub, "pages");

    let snapshot = h.github.fetch_pr(REPO, PrNumber(7)).unwrap();
    assert_eq!(snapshot.checks.len(), 202);
    let failed: Vec<&str> = snapshot
        .checks
        .iter()
        .filter(|check| check.state == CheckState::Failed)
        .map(|check| check.name.as_str())
        .collect();
    assert_eq!(failed, ["late", "late-status"]);
}

#[test]
fn a_wait_past_the_cap_is_returned_with_the_time_github_gave_and_not_slept() {
    let get = "GET /repos/example/widgets/pulls/7";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(get, 429, r#"{"message": "Too many requests"}"#).header("retry-after", "3600"),
    ]);
    let h = harness(&stub, "long-wait");

    let error = h.github.fetch_pr(REPO, PrNumber(7)).unwrap_err();
    match error {
        PortError::RateLimited { wait, .. } => assert_eq!(wait, Duration::from_secs(3600)),
        other => panic!("expected RateLimited, got {other}"),
    }
    assert!(h.slept.borrow().is_empty());
    assert_eq!(stub.sent().len(), 3);
}

/// #172: a 5xx answer is GitHub down, not a failed call: the adapter returns
/// a wait the conductor ends its pass on, and does not retry it itself.
#[test]
fn a_5xx_answer_is_a_wait_and_not_a_failure() {
    let get = "GET /repos/example/widgets/pulls/7";
    let merge = "PUT /repos/example/widgets/pulls/7/merge";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(get, 502, r#"{"message": "Server Error"}"#),
        reply(get, 503, "<html>unavailable</html>"),
        reply(merge, 500, r#"{"message": "Server Error"}"#),
    ]);
    let h = harness(&stub, "outage");
    let head = CommitSha("c1".to_string());

    for error in [
        h.github.fetch_pr(REPO, PrNumber(7)).unwrap_err(),
        h.github.fetch_pr(REPO, PrNumber(7)).unwrap_err(),
        h.github
            .merge(REPO, PrNumber(7), &head, &Squash::default())
            .unwrap_err(),
    ] {
        match error {
            PortError::RateLimited { wait, message, .. } => {
                assert_eq!(wait, OUTAGE_WAIT);
                assert!(message.contains("GitHub answered 5"), "{message}");
            }
            other => panic!("expected a wait, got {other}"),
        }
    }
    assert!(h.slept.borrow().is_empty());
    assert_eq!(stub.sent().len(), 5);
}

/// A stub whose URL every connection to is refused and no listener can take:
/// binding port 0 hands out some other port, so nothing ever listens on 0.
/// A freed ephemeral port is no good: a parallel test's stub can be handed
/// it, and a request meant to be refused eats that stub's script (t-528).
fn refused_stub() -> Stub {
    let mut stub = Stub::start(Vec::new());
    stub.url = "http://127.0.0.1:0".to_string();
    stub
}

/// #172: a connection GitHub never answers is a wait too.
#[test]
fn a_refused_connection_is_a_wait_and_not_a_failure() {
    let stub = refused_stub();
    let h = harness(&stub, "refused");

    match h.github.fetch_pr(REPO, PrNumber(7)).unwrap_err() {
        PortError::RateLimited { wait, message, .. } => {
            assert_eq!(wait, OUTAGE_WAIT);
            assert!(message.contains("GET "), "{message}");
        }
        other => panic!("expected a wait, got {other}"),
    }
}

/// The flake behind `instances_sharing_a_cache_make_one_token` (t-528): the
/// refused test used to free an ephemeral port and send a request to it.
/// Parallel tests bind port 0 too, so another test's stub could be handed that
/// port in between, and the request used up the first line of its script. A
/// listener binding the address `refused_stub` points at must never get that
/// port, and must see no connection from a request sent to it.
#[test]
fn a_refused_connection_test_must_not_reach_a_listener_that_took_its_port() {
    let stub = refused_stub();
    let refused_port: u16 = stub.url.rsplit(':').next().unwrap().parse().unwrap();
    // Another test's stub binds the refused address, as the kernel may hand it out.
    let taken = std::net::TcpListener::bind(("127.0.0.1", refused_port)).unwrap();
    assert_ne!(
        taken.local_addr().unwrap().port(),
        refused_port,
        "a listener can take the port the refused test sends to"
    );
    taken.set_nonblocking(true).unwrap();
    let h = harness(&stub, "refused-taken");

    let _ = h.github.fetch_pr(REPO, PrNumber(7));

    // fetch_pr has returned: any connection it made is in the backlog already.
    let accepted = taken.accept();
    assert!(
        matches!(&accepted, Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
        "the refused-connection test's request reached another listener: {accepted:?}"
    );
}

#[test]
fn calls_are_logged_with_the_ticket_they_were_made_for() {
    let status = "POST /repos/example/widgets/statuses/c1";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(status, 201, "{}"),
        reply(status, 201, "{}"),
    ]);
    let h = harness(&stub, "ticket-log");
    let commit = CommitSha("c1".to_string());
    let github: &dyn GitHub = &h.github;

    github
        .for_ticket(TicketId(3))
        .post_status(REPO, &commit, ReviewStatus::Approved)
        .unwrap();
    github
        .post_status(REPO, &commit, ReviewStatus::Approved)
        .unwrap();

    let tickets: Vec<Option<TicketId>> = h
        .store
        .github_calls(Timestamp(0))
        .unwrap()
        .into_iter()
        .map(|(_, call)| call.ticket)
        .collect();
    // The token calls made inside a ticket's call belong to that ticket.
    assert_eq!(
        tickets,
        [
            Some(TicketId(3)),
            Some(TicketId(3)),
            Some(TicketId(3)),
            None
        ]
    );
}

#[test]
fn a_branch_name_with_an_ampersand_is_searched_whole() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            "GET /repos/example/widgets/pulls?state=open&head=example%3Afix%2Fa%26b",
            200,
            &format!("[{}]", pull(7, "open", "null", "c1")),
        ),
        reply("PATCH /repos/example/widgets/pulls/7", 200, "{}"),
    ]);
    let h = harness(&stub, "encoded");
    let request = OpenPr {
        draft: false,
        labels: Vec::new(),
        branch: "fix/a&b".to_string(),
        ..open_pr_request()
    };

    assert_eq!(h.github.open_pr(&request).unwrap(), PrNumber(7));
}

#[test]
fn a_create_that_loses_the_race_returns_the_pr_that_won() {
    let list = "GET /repos/example/widgets/pulls?state=open&head=example%3Ayard%2Ft-1";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(list, 200, "[]"),
        reply(
            "POST /repos/example/widgets/pulls",
            422,
            r#"{"message": "Validation Failed", "errors": [{"resource": "PullRequest",
                "code": "custom",
                "message": "A pull request already exists for example:yard/t-1."}]}"#,
        ),
        reply(list, 200, &format!("[{}]", pull(9, "open", "null", "c1"))),
        reply("PATCH /repos/example/widgets/pulls/9", 200, "{}"),
    ]);
    let h = harness(&stub, "race");

    assert_eq!(h.github.open_pr(&open_pr_request()).unwrap(), PrNumber(9));
}

#[test]
fn another_validation_error_on_create_still_fails() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            "GET /repos/example/widgets/pulls?state=open&head=example%3Ayard%2Ft-1",
            200,
            "[]",
        ),
        reply(
            "POST /repos/example/widgets/pulls",
            422,
            r#"{"message": "Validation Failed", "errors": [{"message": "No commits between main and yard/t-1"}]}"#,
        ),
    ]);
    let h = harness(&stub, "invalid");

    let error = h.github.open_pr(&open_pr_request()).unwrap_err();
    assert!(error.to_string().contains("422"), "{error}");
}

#[test]
fn a_wait_over_a_minute_is_returned_at_once_and_one_within_it_is_slept() {
    let get = "GET /repos/example/widgets/pulls/7";
    let mut script = vec![
        installation(),
        token(1),
        // Over the cap by a second: returned, not slept.
        reply(get, 429, r#"{"message": "Too many requests"}"#).header("retry-after", "61"),
        // The fake clock reads 1 s; the window resets at 601 s.
        reply(get, 403, r#"{"message": "API rate limit exceeded"}"#)
            .header("x-ratelimit-remaining", "0")
            .header("x-ratelimit-reset", "601"),
        // At the cap exactly: slept, then retried.
        reply(get, 429, r#"{"message": "Too many requests"}"#).header("retry-after", "60"),
    ];
    script.extend(read(
        pull(7, "open", "null", "c1"),
        check_runs(&[("build", "completed", r#""success""#)]),
        statuses(&[]),
    ));
    let stub = Stub::start(script);
    let h = harness(&stub, "cap");

    let waits = |error: PortError| match error {
        PortError::RateLimited { wait, .. } => wait,
        other => panic!("expected RateLimited, got {other}"),
    };
    let header = h.github.fetch_pr(REPO, PrNumber(7)).unwrap_err();
    assert_eq!(waits(header), Duration::from_secs(61));
    let reset = h.github.fetch_pr(REPO, PrNumber(7)).unwrap_err();
    assert_eq!(waits(reset), Duration::from_secs(601));
    assert!(h.slept.borrow().is_empty());

    h.github.fetch_pr(REPO, PrNumber(7)).unwrap();
    assert_eq!(*h.slept.borrow(), [Duration::from_secs(60)]);
}

#[test]
fn a_body_that_fails_to_read_is_logged_with_the_status_that_came() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply("GET /repos/example/widgets/pulls/7", 200, "{}")
            .header("x-ratelimit-remaining", "4000")
            .cut(),
    ]);
    let h = harness(&stub, "cut");

    assert!(h.github.fetch_pr(REPO, PrNumber(7)).is_err());
    let calls = h.store.github_calls(Timestamp(0)).unwrap();
    let last = &calls.last().unwrap().1;
    assert_eq!((last.status, last.remaining), (Some(200), Some(4000)));
}

#[test]
fn a_call_log_that_cannot_be_written_does_not_fail_the_call_and_is_reported_once() {
    let status = "POST /repos/example/widgets/statuses/c1";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(status, 201, "{}"),
        reply(status, 201, "{}"),
    ]);
    let h = harness(&stub, "log-down");
    let warned = Rc::new(RefCell::new(Vec::new()));
    let warnings = warned.clone();
    let github = LiveGitHub::new(
        live_config(&stub, h.key.to_path_buf()),
        h.clock.clone(),
        Box::new(|_| Err(StoreError::NoTicket(TicketId(1)))),
    )
    .with_warn(Box::new(move |message| {
        warnings.borrow_mut().push(message.to_string())
    }));
    let commit = CommitSha("c1".to_string());

    for _ in 0..2 {
        github
            .post_status(REPO, &commit, ReviewStatus::Approved)
            .unwrap();
    }
    assert_eq!(warned.borrow().len(), 1, "{:?}", warned.borrow());
}

/// A GitHub that answers like the real one for one ticket whose PR is #1.
fn one_ticket_router(line: &str) -> Reply {
    let ok = |body: &str| reply("", 200, body);
    match line {
        "GET /repos/example/widgets/installation" => installation(),
        "POST /app/installations/42/access_tokens" => token(1),
        "GET /repos/example/widgets/pulls?state=open&head=example%3Ayard%2Ft-1" => ok("[]"),
        "POST /repos/example/widgets/pulls" => reply("", 201, &pull(1, "open", "null", "c1")),
        "GET /repos/example/widgets/pulls/1" => ok(&pull(1, "open", "null", "c1")),
        // The merge step writes the PR's title and body again (t-644).
        "PATCH /repos/example/widgets/pulls/1" => ok(&pull(1, "open", "null", "c1")),
        "GET /repos/example/widgets/commits/c1/check-runs?per_page=100&page=1" => {
            ok(&check_runs(&[("ci", "completed", r#""success""#)]))
        }
        "GET /repos/example/widgets/commits/c1/status?per_page=100&page=1" => ok(&statuses(&[])),
        // The build brief reads main's CI for its known failing tests.
        "GET /repos/example/widgets/commits/main/check-runs?per_page=100&page=1" => {
            ok(&check_runs(&[("ci", "completed", r#""success""#)]))
        }
        "GET /repos/example/widgets/commits/main/status?per_page=100&page=1" => ok(&statuses(&[])),
        "POST /repos/example/widgets/statuses/c1" => reply("", 201, "{}"),
        "PUT /repos/example/widgets/pulls/1/merge" => ok(r#"{"sha": "m1", "merged": true}"#),
        // Green CI with no rerun recorded asks whether a rerun was lost.
        "GET /repos/example/widgets/actions/runs?head_sha=c1&per_page=100&page=1" => ok(
            r#"{"total_count": 1, "workflow_runs": [{"id": 3, "run_attempt": 1,
                "status": "completed", "conclusion": "success"}]}"#,
        ),
        other => reply("", 599, &format!("unexpected `{other}`")),
    }
}

/// The count the PR body reports: a real conductor run, from open PR to
/// merge, on fake git and a fake job runner, against the live adapter on the
/// HTTP stub. Every row logged for the ticket is counted.
#[test]
fn one_ticket_from_open_pr_to_merge_logs_twenty_five_calls() {
    let stub = Stub::serve(one_ticket_router);
    let h = harness(&stub, "conductor");
    let ticket = h
        .store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: REPO.to_string(),
            title: "Add the widget".to_string(),
            body: "It should hold three items.".to_string(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: crate::types::Tier::Normal,
        })
        .unwrap()
        .id;
    let (git, jobs) = (FakeGit::new(), FakeJobRunner::new());
    let passes = crate::testing::TempDir::new("gh-passes", "conductor");
    let conductor = Conductor {
        fresh: None,
        store: &h.store,
        github: &h.github,
        jobs: &jobs,
        git: &git,
        config: Config {
            merge_check: None,
            migrations: None,
            quota: Default::default(),
            holder: "lane-a".to_string(),
            host: "test-host".to_string(),
            lease: Duration::from_secs(600),
            passes: passes.to_path_buf(),
            deep_paths: Vec::new(),
            ci_start: Duration::from_secs(15 * 60),
            required_checks: Vec::new(),
            main_checks: Vec::new(),
            waits: Default::default(),
            environment_hints: Vec::new(),
            docs: Default::default(),
            merge: Default::default(),
            receipt_days: 0,
            merge_lock_lease: std::time::Duration::from_secs(60),
            pull_requests: Default::default(),
            check_timeout: std::time::Duration::from_secs(1800),
            pipelines: Default::default(),
            pr_template: Default::default(),
            briefs: std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("briefs")
                .into(),
            title_max: 80,
            dispatch_stop_after: 5,
            failed_test_pattern: None,
            second_review: None,
        },
    };

    let report = conductor.run(ticket).unwrap();

    assert_eq!(report.outcome, Outcome::Done);
    let calls = h.store.github_calls(Timestamp(0)).unwrap();
    let for_ticket = calls
        .iter()
        .filter(|(_, call)| call.ticket == Some(ticket))
        .count();
    // The behaviour review is a second pass at the review step: one more PR read.
    // Green CI with no rerun recorded lists the commit's Actions runs once.
    // The build brief reads main's CI once for its known failing tests: two more.
    // The merge step writes the PR's title and body again: two more.
    assert_eq!(for_ticket, 25, "{:?}", stub.lines());
    assert_eq!(calls.len(), for_ticket, "a call was logged for no ticket");
}

#[test]
fn the_retries_of_one_call_never_sleep_longer_than_a_minute_in_total() {
    let get = "GET /repos/example/widgets/pulls/7";
    let mut script = vec![installation(), token(1)];
    for _ in 0..2 {
        script.push(
            reply(get, 429, r#"{"message": "Too many requests"}"#).header("retry-after", "40"),
        );
    }
    let stub = Stub::start(script);
    let h = harness(&stub, "budget");

    let limited = h.github.fetch_pr(REPO, PrNumber(7)).unwrap_err();
    assert!(limited.to_string().contains("rate limited"), "{limited}");
    assert_eq!(*h.slept.borrow(), [Duration::from_secs(40)]);
}

/// A lease with `left` to run, as the keeper last wrote it.
fn lease_left(h: &Harness, left: Duration) -> Arc<LockWatch> {
    LockWatch::new(h.clock.now().plus(left))
}

const MERGE_PUT: &str = "PUT /repos/example/widgets/pulls/72/merge";

fn merge_ok() -> Reply {
    reply(
        MERGE_PUT,
        200,
        r#"{"sha": "m1", "merged": true, "message": "ok"}"#,
    )
}

fn merge_puts(stub: &Stub) -> usize {
    stub.lines().into_iter().filter(|l| l == MERGE_PUT).count()
}

/// t-473 (D-473-3): a merge call asleep for a rate limit does not send again
/// once the merge lock's keeper reports the lock lost; the call is not made
/// after the lease could have run out.
#[test]
fn a_merge_whose_lock_is_lost_during_a_rate_limit_sleep_is_not_sent_again() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(MERGE_PUT, 429, r#"{"message": "Too many requests"}"#).header("retry-after", "5"),
        merge_ok(),
    ]);
    let h = harness(&stub, "lock-lost");
    let watch = lease_left(&h, Duration::from_secs(60));
    let flag = watch.clone();
    let github = h.github.with_sleep(Box::new(move |_| flag.lose()));

    let error = github
        .merge_unless_lost(
            REPO,
            PrNumber(72),
            &CommitSha("c1".to_string()),
            &Squash::default(),
            &watch,
        )
        .unwrap_err();

    assert!(matches!(error, PortError::LockLost { .. }), "{error:?}");
    assert_eq!(merge_puts(&stub), 1, "{:?}", stub.lines());
}

/// t-473 (D-473-5): a merge request already sent and still pending when the
/// keeper reports the lock lost is waited for, not given up: it cannot be
/// taken back, and the caller still holds the lock while it is pending, so
/// its answer is the call's answer and it is not sent a second time.
#[test]
fn a_merge_request_pending_when_the_lock_is_lost_is_waited_for() {
    let watch = LockWatch::new(Timestamp(i64::MAX));
    let flag = watch.clone();
    let stub = Stub::start(vec![
        installation(),
        token(1),
        merge_ok().before_send(move || flag.lose()),
    ]);
    let h = harness(&stub, "lock-lost-pending");

    let merged = h
        .github
        .merge_unless_lost(
            REPO,
            PrNumber(72),
            &CommitSha("c1".to_string()),
            &Squash::default(),
            &watch,
        )
        .unwrap();

    assert_eq!(merged, CommitSha("m1".to_string()));
    assert_eq!(merge_puts(&stub), 1, "{:?}", stub.lines());
}

/// t-473 (D-473-7): a merge request is not sent when the lease has no more
/// than the request's 30 seconds left, though the keeper has not given up
/// the lock (it was late, or the process was suspended): nothing goes out.
#[test]
fn a_merge_is_not_sent_when_the_lease_has_no_more_than_the_request_timeout_left() {
    let stub = Stub::start(vec![installation(), token(1), merge_ok()]);
    let h = harness(&stub, "lease-short");
    let watch = lease_left(&h, Duration::from_secs(30));

    let error = h
        .github
        .merge_unless_lost(
            REPO,
            PrNumber(72),
            &CommitSha("c1".to_string()),
            &Squash::default(),
            &watch,
        )
        .unwrap_err();

    assert!(matches!(error, PortError::LockLost { .. }), "{error:?}");
    assert!(!watch.lost());
    assert!(stub.lines().is_empty(), "{:?}", stub.lines());
}

/// t-473 (D-473-7): the lease is read again before a retry: one that had
/// more than the timeout left at the first send and has no more after the
/// rate limit's wait is not sent again.
#[test]
fn a_merge_is_not_sent_again_when_the_wait_leaves_the_lease_short() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(MERGE_PUT, 429, r#"{"message": "Too many requests"}"#).header("retry-after", "5"),
        merge_ok(),
    ]);
    let h = harness(&stub, "lease-short-after-wait");
    let watch = lease_left(&h, Duration::from_secs(40));
    let clock = h.clock.clone();
    let github = h
        .github
        .with_sleep(Box::new(move |_| clock.advance(Duration::from_secs(20))));

    let error = github
        .merge_unless_lost(
            REPO,
            PrNumber(72),
            &CommitSha("c1".to_string()),
            &Squash::default(),
            &watch,
        )
        .unwrap_err();

    assert!(matches!(error, PortError::LockLost { .. }), "{error:?}");
    assert_eq!(merge_puts(&stub), 1, "{:?}", stub.lines());
}

/// A post or merge under the review gate is bounded as a whole: a retry whose
/// start would come after the gated call used its time is not sent.
#[test]
fn a_status_post_is_not_sent_again_after_the_gated_call_used_its_time() {
    let status = "POST /repos/example/widgets/statuses/c1";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(status, 429, r#"{"message": "Too many requests"}"#).header("retry-after", "5"),
        reply(status, 201, "{}"),
    ]);
    let h = harness(&stub, "gated-deadline");
    let clock = h.clock.clone();
    let github = h
        .github
        .with_sleep(Box::new(move |_| clock.advance(Duration::from_secs(25))));

    let error = github
        .post_status(REPO, &CommitSha("c1".to_string()), ReviewStatus::Approved)
        .unwrap_err();

    assert!(matches!(error, PortError::RateLimited { .. }), "{error:?}");
    let posts = stub.lines().into_iter().filter(|l| l == status).count();
    assert_eq!(posts, 1, "{:?}", stub.lines());
}

/// A lease with more than the timeout left lets the merge go.
#[test]
fn a_merge_is_sent_when_the_lease_has_more_than_the_request_timeout_left() {
    let stub = Stub::start(vec![installation(), token(1), merge_ok()]);
    let h = harness(&stub, "lease-enough");
    let watch = lease_left(&h, Duration::from_secs(31));

    let merged = h
        .github
        .merge_unless_lost(
            REPO,
            PrNumber(72),
            &CommitSha("c1".to_string()),
            &Squash::default(),
            &watch,
        )
        .unwrap();

    assert_eq!(merged, CommitSha("m1".to_string()));
}

/// Page `page` of the Actions runs on c1: (id, attempt, status, conclusion).
fn runs_on_c1(page: u32, runs: &[(i64, u32, &str, &str)]) -> Reply {
    let runs: Vec<String> = runs
        .iter()
        .map(|(id, attempt, status, conclusion)| {
            format!(
                r#"{{"id": {id}, "run_attempt": {attempt}, "status": "{status}",
                    "conclusion": {conclusion}}}"#
            )
        })
        .collect();
    reply(
        &format!("GET /repos/example/widgets/actions/runs?head_sha=c1&per_page=100&page={page}"),
        200,
        &format!(
            r#"{{"total_count": {}, "workflow_runs": [{}]}}"#,
            runs.len(),
            runs.join(",")
        ),
    )
}

/// Page `page` of the first attempt's jobs of `run`: (id, status, conclusion).
fn first_attempt_jobs(run: i64, page: u32, jobs: &[(i64, &str, &str)]) -> Reply {
    let jobs: Vec<String> = jobs
        .iter()
        .map(|(id, status, conclusion)| {
            format!(r#"{{"id": {id}, "status": "{status}", "conclusion": {conclusion}}}"#)
        })
        .collect();
    reply(
        &format!(
            "GET /repos/example/widgets/actions/runs/{run}/attempts/1/jobs?per_page=100&page={page}"
        ),
        200,
        &format!(
            r#"{{"total_count": {}, "jobs": [{}]}}"#,
            jobs.len(),
            jobs.join(",")
        ),
    )
}

fn rerun_post(run: i64, status: u16, body: &str) -> Reply {
    reply(
        &format!("POST /repos/example/widgets/actions/runs/{run}/rerun-failed-jobs"),
        status,
        body,
    )
}

fn rerun_c1(stub: &Stub, test: &str) -> Rerun {
    let h = harness(stub, test);
    h.github
        .rerun_failed(REPO, &CommitSha("c1".to_string()))
        .unwrap()
}

fn posts(stub: &Stub) -> Vec<String> {
    let lines = stub.lines().into_iter();
    lines
        .filter(|line| line.starts_with("POST /repos"))
        .collect()
}

const FAILURE: &str = r#""failure""#;
const SUCCESS: &str = r#""success""#;

#[test]
fn rerun_failed_reruns_each_failed_first_attempt_once_and_names_the_failed_tests() {
    let log = "2026-12-01T10:00:00Z test store::a ... ok\n\
               2026-12-01T10:00:01Z test store::b ... FAILED\n";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        // Run 1 failed on its first attempt; run 2 passed; run 3 was rerun
        // already, by an earlier call that crashed before it was recorded.
        runs_on_c1(
            1,
            &[
                (1, 1, "completed", FAILURE),
                (2, 1, "completed", SUCCESS),
                (3, 2, "in_progress", "null"),
            ],
        ),
        first_attempt_jobs(
            1,
            1,
            &[(11, "completed", SUCCESS), (12, "completed", FAILURE)],
        ),
        reply("GET /repos/example/widgets/actions/jobs/12/logs", 200, log),
        rerun_post(1, 201, "{}"),
        first_attempt_jobs(3, 1, &[(31, "completed", FAILURE)]),
        // An expired log names nothing and fails nothing.
        reply(
            "GET /repos/example/widgets/actions/jobs/31/logs",
            410,
            r#"{"message": "Gone"}"#,
        ),
    ]);
    assert_eq!(
        rerun_c1(&stub, "rerun"),
        Rerun::Requested {
            runs: vec![
                RunAttempt { run: 1, attempt: 2 },
                RunAttempt { run: 3, attempt: 2 }
            ],
            tests: vec!["store::b".to_string()],
        }
    );
    assert_eq!(
        posts(&stub),
        ["POST /repos/example/widgets/actions/runs/1/rerun-failed-jobs"]
    );
}

#[test]
fn a_failed_job_whose_log_names_no_test_is_named_by_its_workflow_and_job() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            "GET /repos/example/widgets/actions/runs?head_sha=c1&per_page=100&page=1",
            200,
            r#"{"total_count": 1, "workflow_runs": [{"id": 1, "name": "CI",
                "run_attempt": 1, "status": "completed", "conclusion": "failure"}]}"#,
        ),
        reply(
            "GET /repos/example/widgets/actions/runs/1/attempts/1/jobs?per_page=100&page=1",
            200,
            r#"{"total_count": 2, "jobs": [
                {"id": 11, "name": "lint", "status": "completed", "conclusion": "failure"},
                {"id": 12, "name": "test", "status": "completed", "conclusion": "failure"}]}"#,
        ),
        reply(
            "GET /repos/example/widgets/actions/jobs/11/logs",
            200,
            "error: unused\n",
        ),
        reply(
            "GET /repos/example/widgets/actions/jobs/12/logs",
            200,
            "test store::b ... FAILED\n",
        ),
        rerun_post(1, 201, "{}"),
    ]);
    let Rerun::Requested { tests, .. } = rerun_c1(&stub, "rerun-job-name") else {
        panic!("expected a rerun");
    };
    assert_eq!(tests, ["job:CI/lint", "store::b"]);
}

fn one_failed_job_run(log: Reply) -> Vec<Reply> {
    vec![
        installation(),
        token(1),
        reply(
            "GET /repos/example/widgets/actions/runs?head_sha=c1&per_page=100&page=1",
            200,
            r#"{"total_count": 1, "workflow_runs": [{"id": 1, "name": "CI",
                "run_attempt": 1, "status": "completed", "conclusion": "failure"}]}"#,
        ),
        reply(
            "GET /repos/example/widgets/actions/runs/1/attempts/1/jobs?per_page=100&page=1",
            200,
            r#"{"total_count": 1, "jobs": [
                {"id": 12, "name": "console", "status": "completed", "conclusion": "failure"}]}"#,
        ),
        log,
        rerun_post(1, 201, "{}"),
    ]
}

/// CI reads a failed job's log with the repo's `failed_test_pattern`, the
/// patterns of a list one by one, past GitHub's timestamp on each line.
#[test]
fn ci_reads_failed_jobs_with_the_repos_failed_test_pattern() {
    let log = "2026-12-01T10:00:00.1234567Z test store::a ... FAILED\n\
               2026-12-01T10:00:01.1234567Z app.test.js: FAIL the role sheet shows a day\n\
               2026-12-01T10:00:02.1234567Z FAIL headless Chrome: timed out\n";
    let stub = Stub::start(one_failed_job_run(reply(
        "GET /repos/example/widgets/actions/jobs/12/logs",
        200,
        log,
    )));
    let h = harness(&stub, "rerun-pattern");
    let patterns = TestPatterns::Many(vec![
        r"^test (\S+) \.\.\. FAILED$".to_string(),
        r"^app\.test\.js: FAIL (.+)$".to_string(),
        r"^FAIL (headless Chrome):".to_string(),
    ]);
    let github = h.github.with_failed_test_patterns(HashMap::from([(
        REPO.to_string(),
        patterns.compile().unwrap(),
    )]));
    let Rerun::Requested { tests, .. } = github
        .rerun_failed(REPO, &CommitSha("c1".to_string()))
        .unwrap()
    else {
        panic!("expected a rerun");
    };
    assert_eq!(
        tests,
        ["store::a", "the role sheet shows a day", "headless Chrome"]
    );
}

/// A failed job whose log cannot be had still counts: it is named by its
/// workflow and job, so a retry it passes records a flake.
#[test]
fn a_failed_job_with_no_log_is_named_by_its_workflow_and_job() {
    let stub = Stub::start(one_failed_job_run(reply(
        "GET /repos/example/widgets/actions/jobs/12/logs",
        404,
        r#"{"message": "Not Found"}"#,
    )));
    let Rerun::Requested { tests, .. } = rerun_c1(&stub, "rerun-no-log") else {
        panic!("expected a rerun");
    };
    assert_eq!(tests, ["job:CI/console"]);
}

#[test]
fn a_failed_run_with_a_job_still_running_is_not_rerun_yet() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        // Run 1 has a failed job and one still running, so it has no
        // conclusion; run 2 failed and completed, and waits for run 1.
        runs_on_c1(
            1,
            &[(1, 1, "in_progress", "null"), (2, 1, "completed", FAILURE)],
        ),
        first_attempt_jobs(
            1,
            1,
            &[(11, "completed", FAILURE), (12, "in_progress", "null")],
        ),
    ]);
    assert_eq!(rerun_c1(&stub, "rerun-not-yet"), Rerun::NotYet);
    assert!(posts(&stub).is_empty());
}

#[test]
fn a_run_that_timed_out_was_cancelled_or_failed_to_start_is_rerun() {
    for conclusion in ["timed_out", "cancelled", "startup_failure"] {
        let conclusion = format!(r#""{conclusion}""#);
        let stub = Stub::start(vec![
            installation(),
            token(1),
            runs_on_c1(1, &[(1, 1, "completed", &conclusion)]),
            first_attempt_jobs(1, 1, &[(11, "completed", &conclusion)]),
            reply("GET /repos/example/widgets/actions/jobs/11/logs", 200, ""),
            rerun_post(1, 201, "{}"),
        ]);
        let rerun = rerun_c1(&stub, "rerun-other-failures");
        let runs = vec![RunAttempt { run: 1, attempt: 2 }];
        let tests = Vec::new();
        assert_eq!(rerun, Rerun::Requested { runs, tests }, "{conclusion}");
    }
}

#[test]
fn a_rerun_github_refuses_or_no_run_to_rerun_is_refused() {
    for status in [403, 404, 422] {
        let stub = Stub::start(vec![
            installation(),
            token(1),
            runs_on_c1(1, &[(1, 1, "completed", FAILURE)]),
            first_attempt_jobs(1, 1, &[]),
            rerun_post(
                1,
                status,
                r#"{"message": "This workflow run cannot be rerun"}"#,
            ),
        ]);
        let Rerun::Refused(reason) = rerun_c1(&stub, "rerun-refused") else {
            panic!("expected a refusal for {status}");
        };
        assert_eq!(
            reason,
            format!("{status}: This workflow run cannot be rerun")
        );
    }
    let stub = Stub::start(vec![installation(), token(1), runs_on_c1(1, &[])]);
    assert_eq!(
        rerun_c1(&stub, "rerun-none"),
        Rerun::Refused("no failed GitHub Actions run on c1 to rerun".to_string())
    );
}

#[test]
fn rerun_failed_reads_every_page_of_runs_and_of_jobs() {
    // A full first page of passing runs, then the failed run on page two.
    let passing: Vec<(i64, u32, &str, &str)> =
        (100..200).map(|id| (id, 1, "completed", SUCCESS)).collect();
    // A full first page of passing jobs, then the failed job on page two.
    let jobs: Vec<(i64, &str, &str)> = (1000..1100).map(|id| (id, "completed", SUCCESS)).collect();
    let log = "test widgets::late ... FAILED\n";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        runs_on_c1(1, &passing),
        runs_on_c1(2, &[(1, 1, "completed", FAILURE)]),
        first_attempt_jobs(1, 1, &jobs),
        first_attempt_jobs(1, 2, &[(12, "completed", FAILURE)]),
        reply("GET /repos/example/widgets/actions/jobs/12/logs", 200, log),
        rerun_post(1, 201, "{}"),
    ]);
    let runs = vec![RunAttempt { run: 1, attempt: 2 }];
    let tests = vec!["widgets::late".to_string()];
    assert_eq!(
        rerun_c1(&stub, "rerun-pages"),
        Rerun::Requested { runs, tests }
    );
}

#[test]
fn past_reruns_reads_the_runs_past_their_first_attempt_and_asks_for_nothing() {
    let log = "test widgets::late ... FAILED\n";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        // Run 1 failed its first attempt and nobody reran it, run 2 passed,
        // run 3 was rerun, and run 4 is a first attempt still failing.
        runs_on_c1(
            1,
            &[
                (1, 1, "completed", FAILURE),
                (2, 1, "completed", SUCCESS),
                (3, 2, "completed", SUCCESS),
                (4, 1, "in_progress", "null"),
            ],
        ),
        first_attempt_jobs(3, 1, &[(31, "completed", FAILURE)]),
        reply("GET /repos/example/widgets/actions/jobs/31/logs", 200, log),
    ]);
    let h = harness(&stub, "past-reruns");
    let found = h
        .github
        .past_reruns(REPO, &CommitSha("c1".to_string()))
        .unwrap();
    assert_eq!(found.runs, [RunAttempt { run: 3, attempt: 2 }]);
    assert_eq!(found.tests, ["widgets::late"]);
    assert!(posts(&stub).is_empty());
}

#[test]
fn a_failed_actions_check_carries_its_run_and_attempt() {
    let runs = r#"{"total_count": 3, "check_runs": [
        {"id": 51, "name": "test", "status": "completed", "conclusion": "failure",
         "app": {"slug": "github-actions"}},
        {"id": 52, "name": "lint", "status": "completed", "conclusion": "success",
         "app": {"slug": "github-actions"}},
        {"id": 53, "name": "other", "status": "completed", "conclusion": "failure",
         "app": {"slug": "other-ci"}}]}"#;
    let mut script = vec![installation(), token(1)];
    script.extend(read(
        pull(7, "open", "null", "c1"),
        runs.to_string(),
        statuses(&[("legacy", "failure")]),
    ));
    script.push(reply(
        "GET /repos/example/widgets/actions/jobs/51",
        200,
        r#"{"id": 51, "run_id": 9, "run_attempt": 2}"#,
    ));
    let stub = Stub::start(script);
    let h = harness(&stub, "fetch-run");
    let checks = h.github.fetch_pr(REPO, PrNumber(7)).unwrap().checks;
    let attempt = Some(RunAttempt { run: 9, attempt: 2 });
    assert_eq!(
        checks,
        [
            Check {
                run: attempt,
                ..check("test", CheckState::Failed)
            },
            check("lint", CheckState::Passed),
            check("other", CheckState::Failed),
            Check {
                conclusion: None,
                ..check("legacy", CheckState::Failed)
            },
        ]
    );
}

/// parks.md P2: an alert names a check's run and the platform its job runs
/// on, which is the job's runner labels.
#[test]
fn a_failed_actions_check_names_the_platform_its_job_runs_on() {
    let runs = r#"{"total_count": 1, "check_runs": [
        {"id": 51, "name": "test", "status": "completed", "conclusion": "failure",
         "app": {"slug": "github-actions"}}]}"#;
    let mut script = vec![installation(), token(1)];
    script.extend(read(
        pull(7, "open", "null", "c1"),
        runs.to_string(),
        statuses(&[]),
    ));
    script.push(reply(
        "GET /repos/example/widgets/actions/jobs/51",
        200,
        r#"{"id": 51, "run_id": 9, "run_attempt": 2, "labels": ["ubuntu-latest"]}"#,
    ));
    let stub = Stub::start(script);
    let h = harness(&stub, "fetch-platform");
    let checks = h.github.fetch_pr(REPO, PrNumber(7)).unwrap().checks;
    assert_eq!(checks[0].platform.as_deref(), Some("ubuntu-latest"));
    assert_eq!(checks[0].named(), "test (run 9 on ubuntu-latest)");
}

/// parks.md P2: `pending_runs` reads the run and platform of each unfinished
/// Actions check, which `fetch_pr` leaves unread to save a call each.
#[test]
fn pending_runs_names_the_run_and_platform_of_each_unfinished_actions_check() {
    let runs = r#"{"total_count": 3, "check_runs": [
        {"id": 61, "name": "test (macos-14)", "status": "queued", "conclusion": null,
         "app": {"slug": "github-actions"}},
        {"id": 62, "name": "lint", "status": "completed", "conclusion": "success",
         "app": {"slug": "github-actions"}},
        {"id": 63, "name": "docs", "status": "in_progress", "conclusion": null,
         "app": {"slug": "other-ci"}}]}"#;
    let mut script = vec![installation(), token(1)];
    script.extend([
        reply(
            "GET /repos/example/widgets/commits/c1/check-runs?per_page=100&page=1",
            200,
            runs,
        ),
        reply(
            "GET /repos/example/widgets/commits/c1/status?per_page=100&page=1",
            200,
            &statuses(&[]),
        ),
        reply(
            "GET /repos/example/widgets/actions/jobs/61",
            200,
            r#"{"id": 61, "run_id": 8, "run_attempt": 1, "labels": ["self-hosted", "macOS"]}"#,
        ),
    ]);
    let stub = Stub::start(script);
    let h = harness(&stub, "pending-runs");
    let pending = h.github.pending_runs(REPO, "c1").unwrap();
    let named: Vec<String> = pending.iter().map(Check::named).collect();
    assert_eq!(
        named,
        ["test (macos-14) (run 8 on self-hosted/macOS)", "docs"]
    );
}

#[test]
fn base_ci_is_red_only_once_every_check_on_the_base_branch_finished() {
    let base = |runs: String, statuses_json: String| {
        vec![
            reply(
                "GET /repos/example/widgets/commits/main/check-runs?per_page=100&page=1",
                200,
                &runs,
            ),
            reply(
                "GET /repos/example/widgets/commits/main/status?per_page=100&page=1",
                200,
                &statuses_json,
            ),
        ]
    };
    let mut script = vec![installation(), token(1)];
    script.extend(base(
        check_runs(&[("test", "completed", r#""success""#)]),
        statuses(&[]),
    ));
    script.extend(base(
        check_runs(&[("test", "completed", r#""success""#)]),
        statuses(&[("lint", "pending")]),
    ));
    script.extend(base(check_runs(&[]), statuses(&[])));
    script.extend(base(
        check_runs(&[
            ("test", "completed", r#""failure""#),
            ("lint", "in_progress", "null"),
        ]),
        statuses(&[]),
    ));
    script.extend(base(
        check_runs(&[
            ("test", "completed", r#""failure""#),
            ("lint", "completed", r#""success""#),
        ]),
        statuses(&[]),
    ));
    let stub = Stub::start(script);
    let h = harness(&stub, "base");
    let answers: Vec<BaseCi> = (0..5).map(|_| h.github.base_ci(REPO).unwrap()).collect();
    use BaseCi::{Green, Pending, Red};
    assert_eq!(answers, [Green, Pending, Pending, Pending, Red]);
}

#[test]
fn a_scoped_token_names_its_one_repo_and_permissions_and_is_logged_with_the_actor() {
    let stub = Stub::start(vec![installation(), token(1), token(2)]);
    let (store, clock) = store();
    let store = Rc::new(store);
    let logger = store.clone();
    let key = key_file("scoped");
    let github = LiveGitHub::new(
        live_config(&stub, key.to_path_buf()),
        clock,
        Box::new(move |call| logger.record_github_call(call)),
    )
    .with_actor("lane:t-1".to_string());
    let permissions = serde_json::json!({ "contents": "read" });

    let issued = github.scoped_token(REPO, &permissions).unwrap();
    // Never cached: each call makes a new one.
    let again = github.scoped_token(REPO, &permissions).unwrap();

    assert_eq!(
        issued,
        GhToken {
            token: "tok-1".to_string(),
            expires_at: "2026-12-01T13:00:00Z".to_string(),
        }
    );
    assert_eq!(again.token, "tok-2");
    let sent: Value = serde_json::from_str(&stub.sent()[1].body).unwrap();
    assert_eq!(
        sent,
        serde_json::json!({ "repositories": ["widgets"], "permissions": { "contents": "read" } })
    );
    let calls = store.github_calls(Timestamp(0)).unwrap();
    assert_eq!(calls.len(), 3);
    assert!(
        calls
            .iter()
            .all(|(_, call)| call.actor.as_deref() == Some("lane:t-1"))
    );
}

#[test]
fn a_scoped_token_whose_calls_cannot_be_logged_is_withheld() {
    let stub = Stub::start(vec![installation(), token(1)]);
    let h = harness(&stub, "scoped-unlogged");
    let github = LiveGitHub::new(
        live_config(&stub, h.key.to_path_buf()),
        h.clock.clone(),
        Box::new(|_| Err(StoreError::NoTicket(TicketId(1)))),
    )
    .with_warn(Box::new(|_| {}))
    .with_actor("lane:t-1".to_string());
    let error = github
        .scoped_token(REPO, &serde_json::json!({ "contents": "read" }))
        .unwrap_err();
    assert!(error.to_string().contains("withheld"), "{error}");
}

#[test]
fn a_worker_s_adapter_takes_its_agents_tokens_from_gh_token_and_signs_nothing() {
    let comments = "GET /repos/example/widgets/issues/9/comments?per_page=100&page=1";
    let stub = Stub::start(vec![
        reply(
            comments,
            200,
            &format!(r#"[{{"id": 1, "body": "{MARKER}", "user": {{"login": "agents[bot]"}}}}]"#),
        ),
        reply(comments, 200, "[]"),
        reply(
            "POST /repos/example/widgets/issues/9/comments",
            201,
            r#"{"id": 3}"#,
        ),
    ]);
    let (store, clock) = store();
    let asked = Rc::new(RefCell::new(Vec::new()));
    let fetched = asked.clone();
    let key = key_file("gh-token");
    let mut config = live_config(&stub, key.to_path_buf());
    config.agents = TokenSource::GhToken {
        fetch: Box::new(move |repo| {
            fetched.borrow_mut().push(repo.to_string());
            Ok(GhToken {
                token: "ghs_from_yardd".to_string(),
                expires_at: "2026-12-01T13:00:00Z".to_string(),
            })
        }),
        login: "agents[bot]".to_string(),
    };
    let github = LiveGitHub::new(
        config,
        clock,
        Box::new(move |call| store.record_github_call(call)),
    );

    // The App's own comment carries the marker: nothing is posted.
    github
        .post_resolution(REPO, IssueNumber(9), MARKER, "Resolved by #7.")
        .unwrap();
    github
        .post_resolution(REPO, IssueNumber(9), MARKER, "Resolved by #7.")
        .unwrap();

    let sent = stub.sent();
    assert_eq!(sent.len(), 3, "{:?}", stub.lines());
    assert!(
        sent.iter()
            .all(|sent| sent.authorization == "Bearer ghs_from_yardd")
    );
    // Cached like a token the key made.
    assert_eq!(*asked.borrow(), [REPO]);
}

#[test]
fn a_key_that_cannot_be_read_names_the_app_and_not_the_path() {
    let stub = Stub::start(vec![]);
    let h = harness(&stub, "no-key");
    let missing = crate::testing::temp_path("no-such-key.pem");
    let config = live_config(&stub, missing.clone());
    let github = LiveGitHub::new(config, h.clock.clone(), Box::new(|_| Ok(())));

    let error = github.fetch_pr(REPO, PrNumber(7)).unwrap_err().to_string();
    assert!(error.contains("agents App"), "{error}");
    assert!(error.contains("cannot read the key file"), "{error}");
    assert!(!error.contains(missing.to_str().unwrap()), "{error}");
    assert!(!error.contains("yard-no-such-key"), "{error}");
}

#[test]
fn instances_sharing_a_cache_make_one_token() {
    let mut script = vec![installation(), token(1)];
    for _ in 0..2 {
        script.extend(read(
            pull(7, "open", "null", "c1"),
            check_runs(&[("build", "completed", r#""success""#)]),
            statuses(&[]),
        ));
    }
    let stub = Stub::start(script);
    let first = harness(&stub, "cache-1");
    let second = harness(&stub, "cache-2");
    let cache = TokenCache::default();
    let (one, two) = (
        first.github.with_cache(cache.clone()),
        second.github.with_cache(cache),
    );

    one.fetch_pr(REPO, PrNumber(7)).unwrap();
    two.fetch_pr(REPO, PrNumber(7)).unwrap();

    let lines = stub.lines();
    let made = lines
        .iter()
        .filter(|line| line.starts_with("POST /app/installations/42/access_tokens"))
        .count();
    assert_eq!(made, 1, "{lines:?}");
}

/// A clock that counts its reads: a pass reads it on its way to making a
/// token, so a second read shows the pass got past the cache.
struct CountedClock {
    inner: Arc<FakeClock>,
    reads: std::sync::atomic::AtomicUsize,
}

impl Clock for CountedClock {
    fn now(&self) -> crate::types::Timestamp {
        self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.now()
    }
}

#[test]
fn passes_that_find_the_token_missing_together_make_one() {
    use std::sync::atomic::Ordering::SeqCst;
    let pulls = || {
        read(
            pull(7, "open", "null", "c1"),
            check_runs(&[("build", "completed", r#""success""#)]),
            statuses(&[]),
        )
    };
    let (_, fake) = store();
    let clock = Arc::new(CountedClock {
        inner: fake.clone(),
        reads: Default::default(),
    });
    // The first pass is making the token when the second starts. The second
    // finds no token, so a second clock read means it went on to make one
    // too; the stub waits for that read before it answers the first.
    let (go, started) = std::sync::mpsc::channel::<()>();
    let go = std::sync::Mutex::new(go);
    let counted = clock.clone();
    let stub = Stub::serve(move |line| {
        let (counted, go) = (counted.clone(), go.lock().unwrap().clone());
        let slow = token(1).before_send(move || {
            let before = counted.reads.load(SeqCst);
            go.send(()).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while counted.reads.load(SeqCst) < before + 2 && std::time::Instant::now() < deadline {
                std::thread::yield_now();
            }
        });
        std::iter::once(installation())
            .chain(std::iter::once(slow))
            .chain(pulls())
            .find(|reply| reply.expect == line)
            .unwrap_or_else(|| reply("", 599, line))
    });
    let (api, key_path) = (stub.url.clone(), key_file("together"));
    let cache = TokenCache::default();
    let pass = move |cache: TokenCache| {
        let clock = clock.clone() as Arc<dyn Clock>;
        let config = config_on(&api, key_path.clone());
        LiveGitHub::new(config, clock, Box::new(|_| Ok(()))).with_cache(cache)
    };
    let first = pass(cache.clone());
    let second = std::thread::spawn(move || {
        started.recv().unwrap();
        pass(cache).fetch_pr(REPO, PrNumber(7)).unwrap();
    });
    first.fetch_pr(REPO, PrNumber(7)).unwrap();
    second.join().unwrap();

    let made = stub
        .lines()
        .iter()
        .filter(|line| line.starts_with("POST /app/installations/42/access_tokens"))
        .count();
    assert_eq!(made, 1);
}

#[test]
fn text_holding_an_installation_token_the_adapter_holds_is_redacted_before_it_is_sent() {
    let held = "ghs_anInstallationTokenYardHolds";
    let patch = || {
        reply(
            "PATCH /repos/example/widgets/pulls/7",
            200,
            r#"{"number": 7, "state": "open"}"#,
        )
    };
    let stub = Stub::start(vec![
        installation(),
        reply(
            "POST /app/installations/42/access_tokens",
            201,
            &format!(r#"{{"token": "{held}", "expires_at": "2026-12-01T13:00:00Z"}}"#),
        ),
        patch(),
        patch(),
    ]);
    let h = harness(&stub, "held-token");
    let redactor = crate::ports::github::redact::Redactor::new(
        Vec::new(),
        Box::new(|_| false),
        None,
        Vec::new(),
    );
    let github = crate::ports::github::redact::Redacting {
        github: &h.github,
        redactor: &redactor,
    };
    // The first call makes the token; the second carries it in its text.
    github.set_pr_body(REPO, PrNumber(7), "first").unwrap();
    github
        .set_pr_body(REPO, PrNumber(7), &format!("the job saw {held}."))
        .unwrap();

    let sent: Value = serde_json::from_str(&stub.sent()[3].body).unwrap();
    assert_eq!(sent["body"], "the job saw [redacted].");
}

#[test]
fn an_issue_state_reads_410_as_closed_and_404_as_an_error() {
    let answer = |status, body: &str| {
        let stub = Stub::start(vec![
            installation(),
            token(1),
            reply("GET /repos/example/widgets/issues/50", status, body),
        ]);
        let h = harness(&stub, "issue-state");
        h.github.issue_state(REPO, IssueNumber(50))
    };
    assert_eq!(
        answer(200, r#"{"state": "open"}"#).unwrap(),
        IssueState::Open
    );
    assert_eq!(
        answer(200, r#"{"state": "closed"}"#).unwrap(),
        IssueState::Closed
    );
    assert_eq!(
        answer(410, r#"{"message": "This issue was deleted"}"#).unwrap(),
        IssueState::Closed
    );
    let error = answer(404, r#"{"message": "Not Found"}"#)
        .unwrap_err()
        .to_string();
    assert!(error.contains("404") && error.contains("#50"), "{error}");
}

#[test]
fn issues_since_lists_every_state_by_update_and_leaves_out_pulls() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            "GET /repos/example/widgets/issues?state=all&sort=updated&direction=asc\
             &since=2026-12-01T09%3A59%3A59Z&per_page=100&page=1",
            200,
            r#"[
                {"number": 3, "title": "Open", "body": null, "labels": [{"name": "yard"}],
                 "milestone": null, "user": {"login": "stranger"}, "state": "open",
                 "updated_at": "2026-12-01T10:00:00Z"},
                {"number": 4, "title": "A pull", "body": "", "labels": [], "milestone": null,
                 "user": {"login": "member"}, "pull_request": {}, "state": "open",
                 "updated_at": "2026-12-01T10:05:00Z"},
                {"number": 5, "title": "Shut", "body": "Done.", "labels": [],
                 "milestone": {"title": "v1"}, "user": {"login": "member"},
                 "state": "closed", "updated_at": "2026-12-01T10:10:00Z"}
            ]"#,
        ),
    ]);
    let h = harness(&stub, "issues-since");
    let polled = h
        .github
        .issues_since(REPO, Some("2026-12-01T10:00:00Z"))
        .unwrap();
    let read: Vec<(i64, IssueState, &str, Option<&str>)> = polled
        .iter()
        .map(|p| {
            (
                p.issue.number.0,
                p.state,
                p.updated_at.as_str(),
                p.issue.milestone.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        read,
        vec![
            (3, IssueState::Open, "2026-12-01T10:00:00Z", None),
            (5, IssueState::Closed, "2026-12-01T10:10:00Z", Some("v1")),
        ]
    );
    assert_eq!(polled[0].issue.author, "stranger");
    assert_eq!(polled[0].issue.labels, vec!["yard".to_string()]);
}

#[test]
fn create_and_write_issue_find_the_milestone_and_send_each_change() {
    let milestones = "GET /repos/example/widgets/milestones?state=all&per_page=100&page=1";
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(milestones, 200, r#"[{"number": 2, "title": "v1"}]"#),
        reply(
            "POST /repos/example/widgets/issues",
            201,
            r#"{"number": 12}"#,
        ),
        reply(milestones, 200, r#"[{"number": 2, "title": "v1"}]"#),
        reply(
            "POST /repos/example/widgets/milestones",
            201,
            r#"{"number": 3, "title": "v2"}"#,
        ),
        reply(
            "PATCH /repos/example/widgets/issues/12",
            200,
            r#"{"number": 12}"#,
        ),
        reply("POST /repos/example/widgets/issues/12/labels", 200, "[]"),
        reply(
            "DELETE /repos/example/widgets/issues/12/labels/area%3Aold%20one",
            404,
            r#"{"message": "Label does not exist"}"#,
        ),
    ]);
    let h = harness(&stub, "create-write-issue");
    let number = h
        .github
        .create_issue(&NewIssue {
            repo: REPO.to_string(),
            title: "Made in yard".to_string(),
            body: "The body.".to_string(),
            labels: vec!["yard".to_string()],
            milestone: Some("v1".to_string()),
        })
        .unwrap();
    assert_eq!(number, IssueNumber(12));
    h.github
        .write_issue(
            REPO,
            number,
            &IssueWrite {
                title: Some("Renamed".to_string()),
                body: None,
                add_labels: vec!["bug".to_string()],
                remove_labels: vec!["area:old one".to_string()],
                milestone: Some(Some("v2".to_string())),
            },
        )
        .unwrap();
    let sent = stub.sent();
    let body = |n: usize| -> Value { serde_json::from_str(&sent[n].body).unwrap() };
    assert_eq!(
        body(3),
        serde_json::json!({"title": "Made in yard", "body": "The body.", "labels": ["yard"],
                           "milestone": 2})
    );
    assert_eq!(body(5), serde_json::json!({"title": "v2"}));
    assert_eq!(
        body(6),
        serde_json::json!({"title": "Renamed", "milestone": 3})
    );
    assert_eq!(body(7), serde_json::json!({"labels": ["bug"]}));
}

const EXPORT: &str = "<!-- yard:export t-1 -->";

/// The export's comment is found by its marker on the App's own comment,
/// edited in place when its text differs and left alone when it is the same.
#[test]
fn an_export_comment_is_edited_in_place_or_left_alone() {
    use crate::ports::github::CommentWrite;
    let comments = "GET /repos/example/widgets/issues/9/comments?per_page=100&page=1";
    let posted = serde_json::json!([
        { "id": 1, "user": { "login": "outsider" }, "body": format!("{EXPORT}\n\nforged") },
        { "id": 5, "user": { "login": "agents[bot]" }, "body": format!("{EXPORT}\n\nold") },
    ])
    .to_string();
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(comments, 200, &posted),
        reply("PATCH /repos/example/widgets/issues/comments/5", 200, "{}"),
        reply(comments, 200, &posted),
    ]);
    let h = harness(&stub, "export-comment");
    let wrote = h.github.upsert_comment(REPO, IssueNumber(9), EXPORT, "new");
    assert_eq!(wrote.unwrap(), CommentWrite::Edited);
    let sent: Value = serde_json::from_str(&stub.sent()[3].body).unwrap();
    assert_eq!(sent["body"], format!("{EXPORT}\n\nnew"));
    let same = h.github.upsert_comment(REPO, IssueNumber(9), EXPORT, "old");
    assert_eq!(same.unwrap(), CommentWrite::Unchanged);
    assert_eq!(stub.lines().len(), 5, "{:?}", stub.lines());
}

/// A label is added by name, and one the issue does not carry is removed
/// with success.
#[test]
fn a_process_label_is_added_and_a_missing_one_removed_quietly() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply("POST /repos/example/widgets/issues/9/labels", 200, "[]"),
        reply(
            "DELETE /repos/example/widgets/issues/9/labels/needs%20triage",
            404,
            r#"{"message": "Label does not exist"}"#,
        ),
    ]);
    let h = harness(&stub, "export-labels");
    h.github.add_label(REPO, IssueNumber(9), "blocked").unwrap();
    h.github
        .remove_label(REPO, IssueNumber(9), "needs triage")
        .unwrap();
    let sent: Value = serde_json::from_str(&stub.sent()[2].body).unwrap();
    assert_eq!(sent["labels"], serde_json::json!(["blocked"]));
}

#[test]
fn the_poll_cursor_is_sent_one_second_early_across_a_year_boundary() {
    use crate::store::stamp_before;
    assert_eq!(
        stamp_before("2027-01-01T00:00:00Z", 1).as_deref(),
        Some("2026-12-31T23:59:59Z")
    );
    assert_eq!(
        stamp_before("2028-03-01T00:00:00Z", 1).as_deref(),
        Some("2028-02-29T23:59:59Z")
    );
    assert_eq!(stamp_before("000000000012", 1), None);
}

/// Order O7: a workflow's runs on a branch, each at its newest attempt, and
/// one attempt's jobs with their conclusions.
#[test]
fn workflow_runs_and_run_jobs_read_the_runs_of_a_workflow_on_a_branch_and_their_jobs() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(
            "GET /repos/example/widgets/actions/workflows/release.yml/runs?branch=main&per_page=20",
            200,
            r#"{"total_count": 2, "workflow_runs": [
                {"id": 9, "run_attempt": 2, "event": "schedule", "head_branch": "main",
                 "status": "completed", "conclusion": "success",
                 "created_at": "2026-12-09T02:00:00Z",
                 "html_url": "https://github.com/example/widgets/actions/runs/9"},
                {"id": 8, "run_attempt": 1, "event": "workflow_dispatch", "head_branch": "main",
                 "status": "in_progress", "conclusion": null,
                 "created_at": "2026-12-08T02:00:00Z",
                 "html_url": "https://github.com/example/widgets/actions/runs/8"}]}"#,
        ),
        reply(
            "GET /repos/example/widgets/actions/runs/9/attempts/2/jobs?per_page=100&page=1",
            200,
            r#"{"total_count": 2, "jobs": [
                {"id": 91, "name": "preflight", "status": "completed", "conclusion": "success"},
                {"id": 92, "name": "publish (linux)", "status": "completed", "conclusion": "skipped"}]}"#,
        ),
    ]);
    let h = harness(&stub, "workflow-runs");
    let runs = h.github.workflow_runs(REPO, "release.yml", "main").unwrap();
    assert_eq!(
        runs,
        [
            super::super::WorkflowRun {
                id: 9,
                attempt: 2,
                event: "schedule".to_string(),
                branch: "main".to_string(),
                status: "completed".to_string(),
                conclusion: Some("success".to_string()),
                created_at: crate::store::parse_stamp("2026-12-09T02:00:00Z").unwrap(),
                url: "https://github.com/example/widgets/actions/runs/9".to_string(),
            },
            super::super::WorkflowRun {
                id: 8,
                attempt: 1,
                event: "workflow_dispatch".to_string(),
                branch: "main".to_string(),
                status: "in_progress".to_string(),
                conclusion: None,
                created_at: crate::store::parse_stamp("2026-12-08T02:00:00Z").unwrap(),
                url: "https://github.com/example/widgets/actions/runs/8".to_string(),
            },
        ]
    );
    let jobs = h
        .github
        .run_jobs(REPO, RunAttempt { run: 9, attempt: 2 })
        .unwrap();
    assert_eq!(
        jobs,
        [
            super::super::RunJob {
                name: "preflight".to_string(),
                conclusion: Some("success".to_string()),
            },
            super::super::RunJob {
                name: "publish (linux)".to_string(),
                conclusion: Some("skipped".to_string()),
            },
        ]
    );
}
