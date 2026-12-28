//! One ticket end to end, and merges sent only while the merge lock holds.

use super::*;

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
        "GET /repos/example/widgets/commits/m0/check-runs?per_page=100&page=1" => {
            ok(&check_runs(&[("ci", "completed", r#""success""#)]))
        }
        "GET /repos/example/widgets/commits/m0/status?per_page=100&page=1" => ok(&statuses(&[])),
        "GET /repos/example/widgets/commits/main/status?per_page=1" => ok(r#"{"sha": "m0"}"#),
        "GET /repos/example/widgets/actions/runs?branch=main&event=push&head_sha=m0&per_page=100&page=1" => {
            ok(
                r#"{"total_count": 1, "workflow_runs": [{"head_sha": "m0", "status": "completed", "conclusion": "success"}]}"#,
            )
        }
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
fn one_ticket_from_open_pr_to_merge_logs_twenty_two_calls() {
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
        told_main_red: Default::default(),
        fresh: None,
        hosts: None,
        others: None,
        store: &h.store,
        code_host: &h.code_host,
        jobs: &jobs,
        git: &git,
        holder: "lane-a".to_string(),
        host: "test-host".to_string(),
        passes: passes.to_path_buf(),
        repo: REPO.to_string(),
        config: std::sync::Arc::new({
            let mut config =
                crate::conductor::settings::testing::config_leased(REPO, Duration::from_secs(600));
            let repo = config.repos.get_mut(REPO).expect("the helper names REPO");
            repo.receipt_days = 0;
            config
        }),
        retake: None,
    };

    let report = conductor.run(ticket).unwrap();

    assert_eq!(report.outcome, Outcome::Done);
    let calls = h.store.github_calls(Timestamp(0)).unwrap();
    let for_ticket = calls
        .iter()
        .filter(|(_, call)| call.ticket == Some(ticket))
        .count();
    // The reviews run before the push, so they read no PR: the first PR read is
    // the CI wait's.
    // Green CI with no rerun recorded lists the commit's Actions runs once.
    // The build brief reads main's CI once for its known failing tests: two
    // more, and two for main's head and its push runs, as checks that all
    // finished are not main's state while a push run on the head waits (t-717).
    // The merge step reads the PR's body for a hand edit, then writes its
    // title and body again: three more.
    assert_eq!(for_ticket, 22, "{:?}", stub.lines());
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

    let limited = h.code_host.fetch_pr(REPO, PrNumber(7)).unwrap_err();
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

/// t-1847: a merge that got no clear answer may still land, so it is sent
/// once and answers `Unknown`: a 5xx, an answer cut short, and a success that
/// cannot be read. The script's last merge would succeed if it were sent.
#[test]
fn a_merge_with_no_answer_is_sent_once_and_answers_unknown() {
    let outage = || reply(MERGE_PUT, 502, r#"{"message": "Bad Gateway"}"#);
    for (name, answer) in [
        ("unknown-5xx", outage()),
        ("unknown-cut", merge_ok().cut()),
        ("unknown-body", reply(MERGE_PUT, 200, "<html>ok</html>")),
    ] {
        let stub = Stub::start(vec![installation(), token(1), answer, merge_ok()]);
        let h = harness(&stub, name);
        let head = CommitSha("c1".to_string());
        let watch = lease_left(&h, Duration::from_secs(60));

        let error = h
            .code_host
            .merge_unless_lost(REPO, PrNumber(72), &head, &Squash::default(), &watch)
            .unwrap_err();

        assert!(
            matches!(error, PortError::Unknown { .. }),
            "{name}: {error:?}"
        );
        assert_eq!(merge_puts(&stub), 1, "{name}: {:?}", stub.lines());
        assert!(h.slept.borrow().is_empty(), "{name}");
    }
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
    let github = h.code_host.with_sleep(Box::new(move |_| flag.lose()));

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
        .code_host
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
        .code_host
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
        .code_host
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
        .code_host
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
        .code_host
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
