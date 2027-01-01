//! Conditional reads must remain fresh without consuming unchanged bodies;
//! validators must never leak between tokens or turn writes conditional.
use super::*;

#[test]
fn repeated_routes_share_answers_and_log_the_wire_status() {
    let run = r#"{"id":1,"head_sha":"c1","status":"completed","conclusion":"success","run_attempt":1,"created_at":"2026-12-09T02:00:00Z","html_url":"https://github.com/example/widgets/actions/runs/1"}"#;
    let mut script = vec![installation(), token(1)];
    for phase in 0..4 {
        let mut reads = read(
            pull(7, "open", "null", "c1").replace("\"head\":", "\"mergeable\":true,\"head\":"),
            check_runs(&[("test", "completed", "\"success\"")]),
            statuses(&[("build", if phase < 2 { "pending" } else { "success" })]),
        );
        reads.push(reply(
            "GET /repos/example/widgets/actions/runs?head_sha=c1&per_page=100&page=1",
            200,
            &format!(r#"{{"workflow_runs":[{run}]}}"#),
        ));
        reads.push(reply("GET /repos/example/widgets/actions/runs/1", 200, run));
        for response in reads {
            script.push(if phase % 2 == 1 {
                reply(&response.expect, 304, "").header("x-ratelimit-remaining", "99")
            } else {
                response.header(
                    "etag",
                    if phase == 0 {
                        "\"first\""
                    } else {
                        "\"second\""
                    },
                )
            });
        }
    }
    let stub = Stub::start(script);
    let h = harness(&stub, "conditional-routes");
    let other = LiveGitHub::new(
        live_config(&stub, h.key.to_path_buf()),
        h.clock.clone(),
        Box::new(|_, _| Ok(())),
    )
    .with_cache(h.code_host.cache.clone());
    let mut previous = None;
    for phase in 0..4 {
        let github = if phase == 1 { &other } else { &h.code_host };
        let pr = github.fetch_pr(REPO, PrNumber(7)).unwrap();
        let runs = github.commit_runs(REPO, "c1").unwrap();
        let run = github.workflow_run(REPO, 1).unwrap().unwrap();
        assert_eq!(pr.head, CommitSha("c1".into()));
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].run, RunAttempt { run: 1, attempt: 1 });
        assert_eq!(run.conclusion.as_deref(), Some("success"));
        let snapshot = format!("{pr:?} {runs:?} {run:?}");
        if phase % 2 == 1 {
            assert_eq!(previous.as_ref(), Some(&snapshot));
        }
        if phase == 2 {
            assert_ne!(previous.as_ref(), Some(&snapshot));
        }
        previous = Some(snapshot);
    }
    let sent = stub.sent();
    for (phase, chunk) in sent[2..].chunks(5).enumerate() {
        let expected = match phase {
            0 => None,
            1 | 2 => Some("\"first\""),
            _ => Some("\"second\""),
        };
        assert!(chunk.iter().all(|s| s.if_none_match.as_deref() == expected));
    }
    let calls = h.store.github_calls(Timestamp(0)).unwrap();
    let confirmed: Vec<_> = calls.iter().filter(|c| c.1.status == Some(304)).collect();
    assert_eq!(confirmed.len(), 5);
    assert!(confirmed.iter().all(|c| c.1.remaining == Some(99)));
}

#[test]
fn writes_null_mergeability_and_new_tokens_have_no_validator() {
    let path = "/repos/example/widgets/pulls/7";
    let line = format!("GET {path}");
    let stub = Stub::start(vec![
        reply(&line, 200, r#"{"mergeable":null}"#).header("etag", "null"),
        reply(&line, 200, r#"{"mergeable":true}"#).header("etag", "ready"),
        reply(&format!("PATCH {path}"), 200, "{}"),
        reply(&line, 200, "{}"),
    ]);
    let h = harness(&stub, "conditional-exclusions");
    for (token, method) in [
        ("one", "GET"),
        ("one", "GET"),
        ("one", "PATCH"),
        ("two", "GET"),
    ] {
        let sent = h
            .code_host
            .send_once(token, method, &format!("{}{path}", stub.url), None);
        assert_eq!(sent.result.unwrap().0.status, 200);
    }
    assert!(stub.sent().iter().all(|s| s.if_none_match.is_none()));
}

#[test]
fn paged_304_keeps_last_page_and_unknown_304_is_an_error() {
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply("GET /list?page=1", 200, "[]")
            .header("etag", "page-one")
            .header(
                "link",
                "<https://example.invalid/list?page=2>; rel=\"last\"",
            ),
        reply("GET /list?page=2", 200, "[]").header("etag", "page-two"),
        reply("GET /list?page=1", 304, ""),
        reply("GET /list?page=2", 304, ""),
        reply("GET /unknown", 304, ""),
    ]);
    let h = harness(&stub, "conditional-pages");
    for _ in 0..2 {
        let first = h
            .code_host
            .call(App::Agents, REPO, "GET", "/list", "/list?page=1", None)
            .unwrap();
        assert_eq!(first.last_page, Some(2));
        for page in 2..=first.last_page.unwrap() {
            h.code_host
                .call(
                    App::Agents,
                    REPO,
                    "GET",
                    "/list",
                    &format!("/list?page={page}"),
                    None,
                )
                .unwrap();
        }
    }
    assert!(
        h.code_host
            .call(App::Agents, REPO, "GET", "/unknown", "/unknown", None)
            .is_err()
    );
    let calls = h.store.github_calls(Timestamp(0)).unwrap();
    assert_eq!(calls.iter().filter(|c| c.1.status == Some(304)).count(), 3);
}

#[test]
fn run_pages_remain_available_for_the_next_round() {
    let cache = TokenCache::default();
    let mut caches = cache.state.caches.lock().unwrap();
    let large = Answer {
        status: 200,
        body: "x".repeat(1_400_000),
        last_page: None,
    };
    let small = Answer {
        status: 200,
        body: "small".into(),
        last_page: None,
    };
    for (url, answer) in [("runs-a", &large), ("runs-b", &large), ("pr", &small)] {
        caches.responses.put("one", url, Some(url.into()), answer);
        assert!(caches.responses.get("one", url).is_some());
    }
    for url in ["runs-a", "runs-b", "pr"] {
        assert!(caches.responses.get("one", url).is_some(), "missing {url}");
    }
    for (url, answer) in [("runs-a", &large), ("runs-b", &large), ("pr", &small)] {
        caches.responses.put("one", url, Some(url.into()), answer);
    }
    for url in ["runs-a", "runs-b", "pr"] {
        assert!(caches.responses.get("one", url).is_some(), "missing {url}");
    }
}

#[test]
fn lru_is_bounded_and_retiring_a_token_drops_its_answers() {
    let cache = TokenCache::default();
    let mut caches = cache.state.caches.lock().unwrap();
    // Two bodies fit the limit and three do not, whatever the limit is.
    let body = "x".repeat(super::super::conditional::LIMIT * 2 / 5);
    let answer = Answer {
        status: 200,
        body,
        last_page: None,
    };
    caches.responses.put("one", "a", Some("a".into()), &answer);
    caches.responses.put("one", "b", Some("b".into()), &answer);
    assert!(caches.responses.get("one", "a").is_some());
    caches.responses.put("one", "c", Some("c".into()), &answer);
    assert!(caches.responses.get("one", "b").is_none());
    assert!(caches.responses.get("one", "a").is_some());
    let huge = Answer {
        status: 200,
        body: "x".repeat(super::super::conditional::LIMIT + 1),
        last_page: None,
    };
    caches
        .responses
        .put("one", "huge", Some("big".into()), &huge);
    assert!(caches.responses.get("one", "huge").is_none());
    caches.retire(
        &mut cache.holdings.lock(),
        Token {
            value: "one".into(),
            renew_at: Timestamp(1),
        },
        Timestamp(0),
    );
    assert!(caches.responses.get("one", "a").is_none());
    assert!(caches.responses.get("one", "c").is_none());
}
