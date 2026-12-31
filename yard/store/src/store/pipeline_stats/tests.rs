#[cfg(test)]
use crate::store::testing::StoreTestEnd;
use std::time::Duration;

use serde_json::json;

use super::*;
use crate::store::testing::{new_ticket, store};
use crate::values::clock::fake::FakeClock;
use crate::values::ids::JobId;
use crate::values::runner::{JobState, Usage};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// A ticket of `repo`.
fn ticket_in(store: &Store, repo: &str) -> TicketId {
    let mut new = new_ticket("t", &[]);
    new.repo = repo.to_string();
    store.new_ticket(&new).unwrap().id
}

/// A job of `kind` on `ticket` that used `tokens` input tokens, and its
/// `job.model_picked` with `session` and `why` (none for a check).
fn job(
    store: &Store,
    ticket: TicketId,
    kind: JobKind,
    tokens: u64,
    session: Option<(&str, Option<&str>)>,
) -> JobId {
    let run = store.start_run(ticket, "host").unwrap();
    let id = store.new_job(run, ticket, kind).unwrap().id;
    let usage = Usage {
        input_tokens: Some(tokens),
        ..Usage::default()
    };
    store
        .finish_job_using(id, JobState::Succeeded, "log", None, &usage)
        .unwrap();
    if kind != JobKind::Check {
        let mut picked = json!({"job": id, "model": "m", "provider": "p"});
        if let Some((session, why)) = session {
            picked["session"] = json!(session);
            if let Some(why) = why {
                picked["why"] = json!(why);
            }
        }
        store
            .append_event(ticket, "job.model_picked", &picked)
            .unwrap();
    }
    id
}

fn event(store: &Store, ticket: TicketId, name: &str, payload: Value) {
    store.append_event(ticket, name, &payload).unwrap();
}

/// A ticket of `repo` that took `rounds` fix rounds and `tokens` tokens in
/// all, its fix jobs in `session` (none: before sessions), merged now.
fn merged(store: &Store, repo: &str, rounds: u32, tokens: u64, session: Option<&str>) -> TicketId {
    let ticket = ticket_in(store, repo);
    let build = session.map(|_| ("new", None));
    job(store, ticket, JobKind::Build, tokens, build);
    for round in 1..=rounds {
        let fix = job(store, ticket, JobKind::Fix, 0, session.map(|s| (s, None)));
        event(
            store,
            ticket,
            "fix.done",
            json!({"job": fix, "commit": "c", "round": round}),
        );
    }
    event(store, ticket, "merge.done", json!({"pr": 1, "commit": "c"}));
    ticket
}

/// A store whose clock is 40 days in, the trial starting at day 30.
fn at_day_forty() -> (Store, std::sync::Arc<FakeClock>, Timestamp) {
    let (store, clock) = store();
    clock.advance(DAY * 40);
    (store, clock, Timestamp(1_000 + 30 * DAY.as_millis() as i64))
}

#[test]
fn pipeline_figures_page_selected_history_without_loading_unrelated_events() {
    let (mut store, clock) = store();
    let since = store.now();
    clock.advance(DAY);
    let id = ticket_in(&store, "example/widgets");
    for _ in 0..130 {
        event(&store, id, "fix.done", json!({}));
    }
    for _ in 0..200 {
        event(&store, id, "padding", json!({}));
    }
    event(&store, id, "merge.done", json!({"pr": 1}));
    let operation = crate::store::testing::count_operation(&mut store);
    let figures = store.pipeline_stats(None, since).unwrap();
    assert_eq!(figures.trial.all.fix_rounds, 130.0);
    assert!(operation.taken().event_rows < 160);
}

#[test]
fn the_split_follows_the_fix_jobs_sessions_and_repeated_findings_are_fixed_claims_left_open() {
    let (store, clock) = store();
    // The baseline: a ticket from before sessions, with two rounds.
    clock.advance(DAY);
    merged(&store, "example/widgets", 2, 900, None);
    clock.advance(DAY * 10);
    let since = store.now();
    clock.advance(DAY);
    // A resumed ticket: its fix claimed findings 1 and 2 fixed and 3 not a
    // defect, and the verify left 1 and 3 open.
    let resumed = ticket_in(&store, "example/widgets");
    job(&store, resumed, JobKind::Build, 100, Some(("new", None)));
    let fix = job(&store, resumed, JobKind::Fix, 50, Some(("resumed", None)));
    job(&store, resumed, JobKind::Check, 10_000, None);
    let claims = json!([
        [1, "fixed: did it"],
        [2, "fixed: also"],
        [3, "not_a_defect: no"]
    ]);
    event(
        &store,
        resumed,
        "fix.done",
        json!({"job": fix, "commit": "c", "round": 1, "findings": [1, 2, 3], "claims": claims}),
    );
    event(
        &store,
        resumed,
        "verify.done",
        json!({"job": 9, "commit": "c", "open": [1, 3]}),
    );
    // A fix that ended asking a question is no round.
    event(
        &store,
        resumed,
        "fix.done",
        json!({"job": fix, "commit": "c", "round": 2, "outcome": "question"}),
    );
    event(
        &store,
        resumed,
        "merge.done",
        json!({"pr": 1, "commit": "c"}),
    );
    // A ticket whose fix started a new session after a reset; its form-less
    // fix claimed fixed every finding but the unclaimed one.
    let new = ticket_in(&store, "example/widgets");
    job(&store, new, JobKind::Build, 100, Some(("new", None)));
    let fix = job(&store, new, JobKind::Fix, 100, Some(("new", Some("reset"))));
    event(
        &store,
        new,
        "fix.done",
        json!({"job": fix, "commit": "c", "round": 1, "findings": [4, 5], "unclaimed": [5]}),
    );
    event(
        &store,
        new,
        "verify.done",
        json!({"job": 9, "commit": "c", "open": [4, 5]}),
    );
    event(&store, new, "merge.done", json!({"pr": 2, "commit": "c"}));
    // Not merged: not counted.
    let open = ticket_in(&store, "example/widgets");
    job(&store, open, JobKind::Build, 7, Some(("new", None)));

    let stats = store.pipeline_stats(None, since).unwrap();
    let trial = &stats.trial;
    assert_eq!(
        (trial.all.tickets, trial.resumed.tickets, trial.new.tickets),
        (2, 1, 1)
    );
    assert_eq!(trial.unrecorded.tickets, 0);
    // The check's tokens are left out.
    assert_eq!(trial.resumed.tokens, 150.0);
    assert_eq!(trial.resumed.fix_rounds, 1.0);
    assert_eq!(trial.resumed.repeated_findings, 1.0);
    assert_eq!(trial.all.repeated_findings, 1.0);
    assert_eq!(
        (trial.new.repeated_findings, trial.new.session_resets),
        (1.0, 1)
    );
    assert_eq!(trial.all.session_resets, 1);
    let base = &stats.baseline.all;
    assert_eq!(
        (base.tickets, base.fix_rounds, base.tokens),
        (1, 2.0, 900.0)
    );
    assert_eq!(stats.baseline.unrecorded.tickets, 1);
    assert_eq!(stats.verdict, "too few tickets to judge");
}

#[test]
fn the_rule_is_kept_only_when_all_three_tests_hold_and_judged_only_on_five_tickets_a_side() {
    let (store, clock, since) = at_day_forty();
    let start = store.now();
    // Ten days before the trial: five baseline tickets, two rounds and 1000
    // tokens each.
    clock.step(Timestamp(since.0 - 10 * DAY.as_millis() as i64));
    for _ in 0..5 {
        merged(&store, "example/widgets", 2, 1_000, Some("resumed"));
    }
    clock.step(start);
    for _ in 0..4 {
        merged(&store, "example/widgets", 1, 1_500, Some("resumed"));
    }
    let stats = store.pipeline_stats(None, since).unwrap();
    assert_eq!(stats.verdict, "too few tickets to judge");
    assert!(stats.tests.iter().all(|test| test.held));

    merged(&store, "example/widgets", 2, 1_500, Some("resumed"));
    let stats = store.pipeline_stats(None, since).unwrap();
    assert_eq!(stats.verdict, "kept");
    let tokens = &stats.tests[2];
    assert_eq!(
        (tokens.name, tokens.resumed, tokens.limit),
        ("tokens", 1_500.0, 1_500.0)
    );

    // One more costly resumed ticket takes tokens over 1.5 times.
    merged(&store, "example/widgets", 0, 3_000, Some("resumed"));
    let stats = store.pipeline_stats(None, since).unwrap();
    assert_eq!(stats.verdict, "not kept");
    let held: Vec<bool> = stats.tests.iter().map(|test| test.held).collect();
    assert_eq!(held, [true, true, false]);
}

#[test]
fn the_windows_are_the_four_weeks_before_the_start_and_the_start_to_now_for_the_repo_asked() {
    let (store, clock, since) = at_day_forty();
    let start = store.now();
    let day = DAY.as_millis() as i64;
    for (at, repo) in [
        (since.0 - 29 * day, "example/widgets"),
        (since.0 - 27 * day, "example/widgets"),
        (since.0 - day, "example/gadgets"),
        (since.0, "example/widgets"),
    ] {
        clock.step(Timestamp(at));
        merged(&store, repo, 0, 0, None);
    }
    clock.step(start);
    // A second merge.done in the trial does not move a ticket merged before.
    let first = TicketId(2);
    event(&store, first, "merge.done", json!({"pr": 1, "commit": "d"}));

    let stats = store.pipeline_stats(None, since).unwrap();
    assert_eq!(
        (stats.baseline.all.tickets, stats.trial.all.tickets),
        (2, 1)
    );
    assert_eq!(stats.baseline.from, Timestamp(since.0 - 28 * day));
    assert_eq!((stats.trial.from, stats.trial.to), (since, start));
    let widgets = store
        .pipeline_stats(Some("example/widgets"), since)
        .unwrap();
    assert_eq!(
        (widgets.baseline.all.tickets, widgets.trial.all.tickets),
        (1, 1)
    );
    assert_eq!(widgets.repo.as_deref(), Some("example/widgets"));
}

#[test]
fn job_endings_questions_claim_to_merge_receipts_and_ci_failures_after_a_passed_check() {
    let (store, clock, since) = at_day_forty();
    // A check that ran 90 seconds on another ticket left the receipt.
    let other = ticket_in(&store, "example/widgets");
    let run = store.start_run(other, "host").unwrap();
    let check = store.new_job(run, other, JobKind::Check).unwrap().id;
    clock.advance(Duration::from_secs(90));
    store
        .finish_job(check, JobState::Succeeded, "log", None)
        .unwrap();

    let ticket = ticket_in(&store, "example/widgets");
    event(
        &store,
        ticket,
        "claim.done",
        json!({"holder": "lane", "worktree": "w"}),
    );
    let build = job(&store, ticket, JobKind::Build, 0, Some(("new", None)));
    event(
        &store,
        ticket,
        "job.retried",
        json!({"job": build, "kind": "build", "rule": "no_result"}),
    );
    event(
        &store,
        ticket,
        "job.retried",
        json!({"job": build, "kind": "review", "rule": "no_verdict"}),
    );
    event(
        &store,
        ticket,
        "parked",
        json!({"step": "build", "reason": "job_failed",
               "seen": "the build job ended its turn twice with no result recorded"}),
    );
    event(&store, ticket, "unparked", json!({"by": "owner"}));
    event(
        &store,
        ticket,
        "parked",
        json!({"step": "fix", "reason": "question", "seen": "?"}),
    );
    clock.advance(Duration::from_secs(600));
    event(&store, ticket, "question.answered", json!({"by": "owner"}));
    // c1 passed its check, by the receipt, and failed CI twice: one
    // failure. c2 failed CI with no check of its own: none.
    event(&store, ticket, "push.done", json!({"commit": "c1"}));
    event(
        &store,
        ticket,
        "check.done",
        json!({"job": 5, "commit": "c1", "receipt": check}),
    );
    event(
        &store,
        ticket,
        "wait_ci.rerun",
        json!({"commit": "c1", "tests": []}),
    );
    event(
        &store,
        ticket,
        "parked",
        json!({"step": "wait_ci", "reason": "ci_failed", "seen": "x"}),
    );
    event(&store, ticket, "push.done", json!({"commit": "c2"}));
    event(
        &store,
        ticket,
        "parked",
        json!({"step": "wait_ci", "reason": "ci_failed", "seen": "x"}),
    );
    clock.advance(Duration::from_secs(400));
    event(
        &store,
        ticket,
        "merge.done",
        json!({"pr": 1, "commit": "c2"}),
    );

    let stats = store.pipeline_stats(None, since).unwrap();
    let all = &stats.trial.all;
    assert_eq!(
        (
            all.model_jobs,
            all.no_result_retries,
            all.no_verdict_retries,
            all.no_result_parks
        ),
        (1, 1, 1, 1)
    );
    assert_eq!((all.questions, all.question_median_secs), (1.0, Some(600)));
    assert_eq!(all.claim_to_merge_median_secs, Some(1_000));
    assert_eq!((all.receipts, all.receipt_saved_secs), (1, 90));
    // Day 40 from the epoch's start is a Tuesday: its week began on day 39.
    let week = crate::store::format_at(Timestamp(39 * DAY.as_millis() as i64));
    assert_eq!(
        stats.trial.ci_failures,
        [CiWeek {
            repo: "example/widgets".to_string(),
            week: week[..10].to_string(),
            failures: 1,
        }]
    );
}

#[test]
fn a_week_begins_on_monday() {
    let day = DAY.as_millis() as i64;
    let (store, _) = store();
    let week = |at| store.week_of(Timestamp(at)).0;
    // 1970-01-01 was a Thursday; the Monday before was 1969-12-29.
    assert_eq!(week(0), -3 * day);
    assert_eq!(week(4 * day), 4 * day);
    assert_eq!(week(11 * day - 1), 4 * day);
}

#[test]
fn a_baseline_of_five_tickets_with_fewer_than_five_resumed_is_too_few_to_judge() {
    let (store, clock, since) = at_day_forty();
    let start = store.now();
    clock.step(Timestamp(since.0 - 10 * DAY.as_millis() as i64));
    for _ in 0..5 {
        merged(&store, "example/widgets", 2, 1_000, None);
    }
    clock.step(start);
    for _ in 0..5 {
        merged(&store, "example/widgets", 1, 1_500, Some("resumed"));
    }
    let stats = store.pipeline_stats(None, since).unwrap();
    assert_eq!(
        (stats.trial.resumed.tickets, stats.baseline.all.tickets),
        (5, 5)
    );
    assert_eq!(stats.baseline.resumed.tickets, 0);
    assert_eq!(stats.verdict, "too few tickets to judge");
}

#[test]
fn a_refused_job_end_form_is_counted_per_ticket_window() {
    let (store, _clock, since) = at_day_forty();
    let id = ticket_in(&store, "example/widgets");
    let run = store.start_run(id, "host").unwrap();
    let job = store.new_job(run, id, JobKind::Build).unwrap();
    for _ in 0..2 {
        store
            .end_job_with_form(id, Some(&job.key), &job.key, "done", "{}")
            .unwrap_err();
    }
    event(&store, id, "merge.done", json!({"pr": 1, "commit": "c"}));
    let stats = store.pipeline_stats(None, since).unwrap();
    assert_eq!(stats.trial.all.form_refusals, 2);
    assert_eq!(stats.baseline.all.form_refusals, 0);
}

#[test]
fn in_los_angeles_the_weeks_and_windows_turn_at_its_midnight() {
    let (store, clock) = store();
    clock.set_los_angeles();
    let at = |text| crate::store::parse_at(text).unwrap();
    clock.step(at("2026-12-21T07:59Z"));
    let before = merged(&store, "example/widgets", 0, 0, None);
    let ticket = ticket_in(&store, "example/widgets");
    let run = store.start_run(ticket, "host").unwrap();
    let check = store.new_job(run, ticket, JobKind::Check).unwrap().id;
    store
        .finish_job(check, JobState::Succeeded, "log", None)
        .unwrap();
    event(&store, ticket, "push.done", json!({"commit": "c1"}));
    event(
        &store,
        ticket,
        "check.done",
        json!({"job": 5, "commit": "c1", "receipt": check}),
    );
    // Sunday 11:59 pm Pacific: already Monday in UTC.
    event(
        &store,
        ticket,
        "wait_ci.rerun",
        json!({"commit": "c1", "tests": []}),
    );
    clock.step(at("2026-12-21T08:00Z"));
    event(
        &store,
        ticket,
        "merge.done",
        json!({"pr": 1, "commit": "c1"}),
    );
    assert_ne!(before, ticket);

    let since = store.day_named("2026-12-21").unwrap().start;
    assert_eq!(since, at("2026-12-21T08:00Z"));
    let stats = store.pipeline_stats(None, since).unwrap();
    assert_eq!(
        (stats.baseline.all.tickets, stats.trial.all.tickets),
        (1, 1)
    );
    assert_eq!(stats.baseline.from, at("2026-11-23T08:00Z"));
    let weeks: Vec<&str> = stats
        .trial
        .ci_failures
        .iter()
        .map(|week| week.week.as_str())
        .collect();
    assert_eq!(weeks, ["2026-12-14"]);

    // Across the 23 hour day, four weeks before a midnight is a midnight.
    clock.step(at("2027-03-30T12:00Z"));
    let since = store.day_named("2027-03-29").unwrap().start;
    let stats = store.pipeline_stats(None, since).unwrap();
    assert_eq!(since, at("2027-03-29T07:00Z"));
    assert_eq!(stats.baseline.from, at("2027-03-01T08:00Z"));
}
