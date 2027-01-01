//! Rate limits, outages, retries and the call log.

use super::*;

#[test]
fn rate_headers_and_authentication_are_kept_for_each_answer() {
    let script = vec![
        installation(),
        token(1),
        reply(
            "GET /repos/example/widgets/pulls/7",
            200,
            &pull(7, "open", "null", "c1"),
        )
        .header("x-ratelimit-limit", "5000")
        .header("x-ratelimit-reset", "3601")
        .header("x-ratelimit-resource", "core"),
        reply(
            "GET /repos/example/widgets/commits/c1/check-runs?per_page=100&page=1",
            200,
            &check_runs(&[]),
        ),
        reply(
            "GET /repos/example/widgets/commits/c1/status?per_page=100&page=1",
            200,
            &statuses(&[]),
        ),
    ];
    let stub = Stub::start(script);
    let h = harness(&stub, "rate-headers");
    h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap();
    let calls = h.store.github_calls(Timestamp(0)).unwrap();
    let routes = h.store.github_route_counts().unwrap();
    assert!(
        routes
            .iter()
            .any(|r| r.route == "/repos/{owner}/{repo}/pulls/{pull_number}"
                && r.account.as_deref() == Some("example"))
    );
    assert!(routes.iter().any(
        |r| r.route == "/app/installations/{installation_id}/access_tokens"
            && r.account.as_deref() == Some("example")
    ));
    let call = &calls[2].1;
    assert_eq!(
        (
            call.rate_limit,
            call.rate_reset,
            call.rate_resource.as_deref(),
            call.installation_token
        ),
        (Some(5000), Some(3601), Some("core"), Some(true))
    );
    assert_eq!(
        (
            calls[0].1.rate_limit,
            calls[0].1.rate_reset,
            calls[0].1.rate_resource.as_deref(),
            calls[0].1.installation_token
        ),
        (None, None, None, Some(false))
    );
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

    let read = h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap();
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

    let error = h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap_err();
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

    h.code_host.mark_ready(REPO, PrNumber(7)).unwrap();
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

    let error = h.code_host.mark_ready(REPO, PrNumber(7)).unwrap_err();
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

    let error = h.code_host.mark_ready(REPO, PrNumber(7)).unwrap_err();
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
    assert!(h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap().draft);
    assert!(!h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap().draft);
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

    let limited = h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap_err();
    assert!(limited.to_string().contains("rate limited"), "{limited}");
    assert_eq!(h.slept.borrow().len(), 3);
    let forbidden = h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap_err();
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

    let snapshot = h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap();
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

    let error = h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap_err();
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
    let stub = Stub::start(vec![
        installation(),
        token(1),
        reply(get, 502, r#"{"message": "Server Error"}"#),
        reply(get, 503, "<html>unavailable</html>"),
    ]);
    let h = harness(&stub, "outage");

    for error in [
        h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap_err(),
        h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap_err(),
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
    assert_eq!(stub.sent().len(), 4);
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

    match h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap_err() {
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

    let _ = h.code_host.fetch_pr(REPO, PrNumber(7));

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
    let github: &dyn GitHub = &h.code_host;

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

    assert_eq!(h.code_host.open_pr(&request).unwrap(), PrNumber(7));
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

    assert_eq!(
        h.code_host.open_pr(&open_pr_request()).unwrap(),
        PrNumber(9)
    );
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

    let error = h.code_host.open_pr(&open_pr_request()).unwrap_err();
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
    let header = h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap_err();
    assert_eq!(waits(header), Duration::from_secs(61));
    let reset = h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap_err();
    assert_eq!(waits(reset), Duration::from_secs(601));
    assert!(h.slept.borrow().is_empty());

    h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap();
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

    assert!(h.code_host.fetch_pr(REPO, PrNumber(7)).is_err());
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
        Box::new(|_, _| Err(StoreError::NoTicket(TicketId(1)))),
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
