//! Scoped tokens, tokens from `yardd`, the shared cache and redaction.

use super::*;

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
        code_host: &h.code_host,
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
            &format!(r#"{{"token": "later-shape-{n}", "expires_at": "2026-12-01T13:00:00Z"}}"#),
        )
    };
    let stub = Stub::start(vec![
        installation(),
        token(1),
        patch(200),
        token(2),
        patch(200),
        patch(401),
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
        redactor.redact_with(
            "later-shape-1 later-shape-2 later-shape-3",
            &cache.held(h.clock.now()),
        )
    };

    code_host.set_pr_body(REPO, PrNumber(7), "first").unwrap();
    h.clock.advance(minutes(50));
    code_host.set_pr_body(REPO, PrNumber(7), "renewed").unwrap();
    assert_eq!(cleaned(), "[redacted] [redacted] later-shape-3");
    code_host.set_pr_body(REPO, PrNumber(7), "dropped").unwrap();
    assert_eq!(cleaned(), "[redacted] [redacted] [redacted]");

    // The first was made 70 minutes ago, the second 20.
    h.clock.advance(minutes(20));
    assert_eq!(cleaned(), "later-shape-1 [redacted] [redacted]");
    h.clock.advance(minutes(50));
    assert_eq!(cleaned(), "later-shape-1 later-shape-2 [redacted]");
}
