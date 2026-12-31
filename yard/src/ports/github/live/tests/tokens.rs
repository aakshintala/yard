//! Scoped tokens, tokens from `yardd`, the shared cache and redaction.

use super::*;

#[test]
fn a_scoped_token_names_its_one_repo_and_permissions_and_is_logged_with_the_actor() {
    let stub = Stub::start(vec![installation(), token(1)]);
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

    assert_eq!(
        issued,
        GhToken {
            token: "tok-1".to_string(),
            expires_at: "2026-12-01T13:00:00Z".to_string(),
        }
    );
    let sent: Value = serde_json::from_str(&stub.sent()[1].body).unwrap();
    assert_eq!(
        sent,
        serde_json::json!({ "repositories": ["widgets"], "permissions": { "contents": "read" } })
    );
    let calls = store.github_calls(Timestamp(0)).unwrap();
    assert_eq!(calls.len(), 2);
    assert!(
        calls
            .iter()
            .all(|(_, call)| call.actor.as_deref() == Some("lane:t-1"))
    );
}

#[test]
fn a_scoped_token_is_reused_until_near_expiry_for_the_same_role_repo_and_permissions() {
    let mut other_repo = installation();
    other_repo.expect = other_repo.expect.replace(REPO, "example/gadgets");
    let stub = Stub::start(vec![
        installation(),
        token(1),
        token(2),
        token(3),
        other_repo,
        token(4),
        token(5),
    ]);
    let h = harness(&stub, "scoped-reuse");
    let cache = TokenCache::default();
    // Each `gh` call has an adapter of its own, on the shared cache.
    let call = |actor: &str, repo: &str, access: &str| {
        LiveGitHub::new(
            live_config(&stub, h.key.to_path_buf()),
            h.clock.clone(),
            Box::new(|_| Ok(())),
        )
        .with_cache(cache.clone())
        .with_actor(actor.to_string())
        .scoped_token(repo, &serde_json::json!({ "contents": access }))
        .unwrap()
        .token
    };

    assert_eq!(call("chief", REPO, "read"), "tok-1");
    assert_eq!(call("chief", REPO, "read"), "tok-1");
    assert_eq!(call("chief", REPO, "write"), "tok-2");
    assert_eq!(call("surveyor", REPO, "read"), "tok-3");
    assert_eq!(call("chief", "example/gadgets", "read"), "tok-4");

    h.clock.advance(Duration::from_secs(50 * 60 - 1));
    assert_eq!(call("chief", REPO, "read"), "tok-1");
    h.clock.advance(Duration::from_secs(1));
    assert_eq!(call("chief", REPO, "read"), "tok-5");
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
        first.code_host.with_cache(cache.clone()),
        second.code_host.with_cache(cache),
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

const FULL_GRANT: &str = r#"{"contents": "write", "pull_requests": "write", "issues": "write",
    "actions": "write", "statuses": "write", "workflows": "write", "checks": "read",
    "metadata": "read"}"#;
const CONDUCTOR: &str = r#"{"contents": "write", "pull_requests": "write", "issues": "write",
    "actions": "write", "checks": "read", "statuses": "read"}"#;
const WITH_WORKFLOWS: &str = r#"{"contents": "write", "pull_requests": "write",
    "issues": "write", "actions": "write", "checks": "read", "statuses": "read",
    "workflows": "write"}"#;

fn granted(permissions: &str) -> Reply {
    let body = format!(r#"{{"id": 42, "app_slug": "agents", "permissions": {permissions}}}"#);
    reply("GET /repos/example/widgets/installation", 200, &body)
}

/// A token answered with `rest` after its value and expiry.
fn answered(value: &str, rest: &str) -> Reply {
    reply(
        "POST /app/installations/42/access_tokens",
        201,
        &format!(r#"{{"token": "{value}", "expires_at": "2026-12-01T13:00:00Z"{rest}}}"#),
    )
}

/// What GitHub answers when it gives `permissions` as asked: `metadata` read
/// comes with them.
fn given(value: &str, permissions: &str) -> Reply {
    let mut permissions: Value = serde_json::from_str(permissions).unwrap();
    permissions["metadata"] = "read".into();
    answered(value, &format!(r#", "permissions": {permissions}"#))
}

fn patched() -> Reply {
    reply(
        "PATCH /repos/example/widgets/pulls/7",
        200,
        r#"{"number": 7, "state": "open"}"#,
    )
}

/// The permissions the token request `sent` names.
fn asked(sent: &crate::ports::github::live::stub::Sent) -> Value {
    assert_eq!(sent.line, "POST /app/installations/42/access_tokens");
    let body: Value = serde_json::from_str(&sent.body).unwrap();
    body["permissions"].clone()
}

/// An adapter on `stub` with two Apps, or with one App in both tables.
fn with_apps(stub: &Stub, key: &KeyFile, one_app: bool) -> LiveGitHub {
    let mut config = live_config(stub, key.to_path_buf());
    if one_app {
        config.reviewer.app_id = AGENTS_APP;
    }
    LiveGitHub::new(config, store().1, Box::new(|_| Ok(())))
}

/// The table of identities.md section 5, "Who may be given what".
#[test]
fn each_caller_is_asked_for_exactly_its_row_with_one_app_and_with_two() {
    use crate::service::{actor::Actor, authz::gh_token_permissions};
    let text = crate::config::testing::full("yard.db");
    let config = crate::config::Config::parse(&text, Path::new("")).unwrap();
    let key = key_file("table");
    let id = |name: &str| Actor::Identity(name.to_string());
    let read = r#"{"contents": "read"}"#;
    // The caller, `--workflows`, `--read-only`, and its row.
    let callers = [
        (id("lane:t-1"), false, false, read),
        (id("worker:review"), false, false, read),
        (id("worker:mac"), false, false, CONDUCTOR),
        (id("role:surveyor"), false, false, CONDUCTOR),
        (id("role:chief"), false, false, CONDUCTOR),
        (id("role:switchyard"), true, false, WITH_WORKFLOWS),
        (Actor::Admin, false, false, CONDUCTOR),
        (Actor::Admin, false, true, read),
    ];
    // What the installation holds, and what the working token is asked for.
    let working = [
        (FULL_GRANT, WITH_WORKFLOWS),
        (CONDUCTOR, CONDUCTOR),
        (
            r#"{"contents": "write", "issues": "read", "administration": "write"}"#,
            r#"{"contents": "write", "issues": "read"}"#,
        ),
    ];
    let json = |text: &str| serde_json::from_str::<Value>(text).unwrap();
    for one_app in [false, true] {
        for (actor, workflows, read_only, row) in &callers {
            let stub = Stub::start(vec![granted(FULL_GRANT), given("tok", row)]);
            let set = gh_token_permissions(actor, *workflows, *read_only, &config).unwrap();
            (with_apps(&stub, &key, one_app).scoped_token(REPO, &set)).unwrap();
            assert_eq!(asked(&stub.sent()[1]), json(row), "{actor:?}");
        }
        for (grant, row) in working {
            let posting = r#"{"statuses": "write"}"#;
            let status = || reply("POST /repos/example/widgets/statuses/c1", 201, "{}");
            let stub = Stub::start(vec![
                granted(grant),
                given("working", row),
                patched(),
                granted(grant),
                given("posting", posting),
                status(),
                status(),
                patched(),
            ]);
            let github = with_apps(&stub, &key, one_app);
            let commit = CommitSha("c1".to_string());
            github.set_pr_body(REPO, PrNumber(7), "one").unwrap();
            (github.post_status(REPO, &commit, ReviewStatus::Approved)).unwrap();
            (github.post_ci_status(REPO, &commit, "success", "ok")).unwrap();
            github.set_pr_body(REPO, PrNumber(7), "two").unwrap();

            let sent = stub.sent();
            assert_eq!(asked(&sent[1]), json(row));
            assert_eq!(asked(&sent[4]), json(posting));
            for (at, token) in [
                (2, "working"),
                (5, "posting"),
                (6, "posting"),
                (7, "working"),
            ] {
                assert_eq!(sent[at].authorization, format!("Bearer {token}"));
            }
        }
    }
}

#[test]
fn a_token_answered_with_more_than_was_asked_or_no_list_is_dropped_and_recorded() {
    for rest in [
        r#", "permissions": {"contents": "write", "statuses": "write"}"#,
        r#", "permissions": {"contents": "write", "administration": "read"}"#,
        "",
    ] {
        let stub = Stub::start(vec![granted(CONDUCTOR), answered("too-wide", rest)]);
        let h = harness(&stub, "too-wide");

        let error = (h.code_host.set_pr_body(REPO, PrNumber(7), "text"))
            .unwrap_err()
            .to_string();

        assert!(error.contains("the token is dropped"), "{error}");
        assert!(!error.contains("too-wide"), "{error}");
        assert_eq!(stub.sent().len(), 2, "{:?}", stub.lines());
        let outcomes: Vec<_> = (h.store.github_calls(Timestamp(0)).unwrap().into_iter())
            .map(|(_, call)| call.outcome)
            .collect();
        assert_eq!(outcomes, [None, Some("wrong_permissions".to_string())]);
    }
}

/// GitHub reads an empty set as none named, and gives the whole grant.
#[test]
fn no_token_is_asked_for_when_the_installation_grants_nothing_yard_needs() {
    let stub = Stub::start(vec![granted(r#"{"metadata": "read"}"#)]);
    let h = harness(&stub, "no-grant");
    let error = (h.code_host.set_pr_body(REPO, PrNumber(7), "text")).unwrap_err();
    assert!(error.to_string().contains("grants none"), "{error}");
    assert_eq!(stub.sent().len(), 1, "{:?}", stub.lines());
}

/// An answer that lists no permissions does not show that the App holds none.
#[test]
fn an_installation_answered_without_permissions_is_an_unreadable_grant() {
    let bare = reply(
        "GET /repos/example/widgets/installation",
        200,
        r#"{"id": 42, "app_slug": "agents"}"#,
    );
    let stub = Stub::start(vec![bare, granted("{}")]);
    let h = harness(&stub, "no-permissions");
    let read = || h.code_host.installation_permissions(App::Agents, REPO);
    let error = read().unwrap_err().to_string();
    assert!(error.contains("lists no permissions"), "{error}");
    assert!(read().unwrap().is_empty());
}

#[test]
fn a_handed_out_token_never_writes_a_result_or_a_rule() {
    let stub = Stub::start(vec![]);
    let h = harness(&stub, "refused-write");
    for name in ["statuses", "checks", "administration"] {
        let error = (h.code_host)
            .scoped_token(
                REPO,
                &serde_json::json!({ "contents": "read", name: "write" }),
            )
            .unwrap_err();
        assert!(error.to_string().contains(name), "{error}");
    }
    assert!(stub.sent().is_empty(), "{:?}", stub.lines());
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
            &format!(
                r#"{{"token": "{held}", "expires_at": "2026-12-01T13:00:00Z", "permissions": {{"metadata": "read"}}}}"#
            ),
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
        code_host: &h.code_host,
        redactor: &redactor,
        failed: &|| {},
    };
    // The first call makes the token; the second carries it in its text.
    github.set_pr_body(REPO, PrNumber(7), "first").unwrap();
    github
        .set_pr_body(REPO, PrNumber(7), &format!("the job saw {held}."))
        .unwrap();

    let sent: Value = serde_json::from_str(&stub.sent()[3].body).unwrap();
    assert_eq!(sent["body"], "the job saw [secret removed].");
}

#[test]
fn a_renewed_token_and_a_dropped_one_are_held_until_their_hour_and_slack_pass() {
    let patch = |status| {
        reply(
            "PATCH /repos/example/widgets/pulls/7",
            status,
            r#"{"number": 7, "state": "open"}"#,
        )
    };
    // Values no shape matches: only the held list can remove them.
    let token = |n| {
        reply(
            "POST /app/installations/42/access_tokens",
            201,
            &format!(
                r#"{{"token": "later-shape-{n}", "expires_at": "2026-12-01T13:00:00Z", "permissions": {{"metadata": "read"}}}}"#
            ),
        )
    };
    let stub = Stub::start(vec![
        installation(),
        token(1),
        patch(200),
        installation(),
        token(2),
        patch(200),
        patch(401),
        installation(),
        token(3),
        patch(200),
    ]);
    let h = harness(&stub, "retired-token");
    let cache = TokenCache::default();
    let code_host = h.code_host.with_cache(cache.clone());
    let minutes = |n: u64| Duration::from_secs(n * 60);
    let redactor = crate::ports::github::redact::Redactor::new(
        Vec::new(),
        Box::new(|_| false),
        None,
        Vec::new(),
    );
    let cleaned = || {
        redactor
            .redact_with(
                "later-shape-1 later-shape-2 later-shape-3",
                &cache.held(h.clock.now()),
            )
            .unwrap()
    };

    code_host.set_pr_body(REPO, PrNumber(7), "first").unwrap();
    h.clock.advance(minutes(50));
    code_host.set_pr_body(REPO, PrNumber(7), "renewed").unwrap();
    assert_eq!(cleaned(), "[secret removed] [secret removed] later-shape-3");
    code_host.set_pr_body(REPO, PrNumber(7), "dropped").unwrap();
    assert_eq!(
        cleaned(),
        "[secret removed] [secret removed] [secret removed]"
    );

    // The first was made 70 minutes ago, the second 20.
    h.clock.advance(minutes(20));
    assert_eq!(cleaned(), "later-shape-1 [secret removed] [secret removed]");
    h.clock.advance(minutes(50));
    assert_eq!(cleaned(), "later-shape-1 later-shape-2 [secret removed]");
}

/// Only yard's own posting token can write a review result, for each form of
/// `[github]` a config may have (identities.md, section 5): `yardd` posts it
/// with that token, and no token it hands out may write one.
#[test]
fn a_review_result_is_written_by_yard_alone_with_one_app_and_with_two() {
    let two = crate::config::testing::full("yard.db");
    let start = two.find("[github.reviewer]").unwrap();
    let end = two.find("[jobs]").unwrap();
    let form = |reviewer: &str| format!("{}{reviewer}{}", &two[..start], &two[end..]);
    let same = "[github.reviewer]\napp_id = 1\nkey_path = \"keys/agents.pem\"\n\n";
    let key = key_file("one-app");
    // The form, and what the App that posts is called in the call log.
    for (text, poster) in [
        (two.clone(), "reviewer"),
        (form(""), "agents"),
        (form(same), "agents"),
    ] {
        let config = crate::config::Config::parse(&text, Path::new("")).unwrap();
        let stub = Stub::start(vec![
            granted(FULL_GRANT),
            given("posting", r#"{"statuses": "write"}"#),
            reply("POST /repos/example/widgets/statuses/c1", 201, "{}"),
        ]);
        let mut live = crate::cli::github_config(&config, "main");
        live.api = stub.url.clone();
        live.reviewer.key_path = Ok(key.to_path_buf());
        if let TokenSource::Key(agents) = &mut live.agents {
            agents.key_path = Ok(key.to_path_buf());
        }
        let (store, clock) = store();
        let store = Rc::new(store);
        let log = store.clone();
        let github = LiveGitHub::new(
            live,
            clock,
            Box::new(move |call| log.record_github_call(call)),
        );

        let write = serde_json::json!({ "contents": "read", "statuses": "write" });
        assert!(github.scoped_token(REPO, &write).is_err());
        assert!(stub.sent().is_empty(), "{:?}", stub.lines());

        let commit = CommitSha("c1".to_string());
        (github.post_status(REPO, &commit, ReviewStatus::Approved)).unwrap();
        assert_eq!(stub.sent()[2].authorization, "Bearer posting");
        let calls = store.github_calls(Timestamp(0)).unwrap();
        assert!(!calls.is_empty());
        assert!(
            calls.iter().all(|(_, call)| call.app == poster),
            "{calls:?}"
        );
    }
}
