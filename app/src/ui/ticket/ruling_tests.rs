//! Tests of the ticket page's Decisions and Runs tabs.

use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};

use super::tests::{click, opened, served, shows, turn};
use super::*;
use crate::fixtures::Fake;
use crate::ui_tests::{MAC, NOW, PHONE, has, on_screen, rect, texts};

const MIN: i64 = 60_000;

fn run(id: i64, kind: &str) -> Value {
    json!({"id": id, "kind": kind, "side": "author", "host": "box", "model": "claude-opus-5-5",
        "started_at": NOW - 60 * MIN, "ended_at": NOW - 51 * MIN, "events": 6, "cost_usd": 1.84, "outcome": "done"})
}

fn with(mut run: Value, edit: Value) -> Value {
    run.as_object_mut()
        .unwrap()
        .extend(edit.as_object().unwrap().clone());
    run
}

/// One of each: running, failed, stopped with no host or model, and done.
fn all_runs() -> Vec<Value> {
    vec![
        with(
            run(24, "review"),
            json!({"side": "review", "started_at": NOW - 12 * MIN, "ended_at": null, "cost_usd": null, "outcome": null}),
        ),
        with(
            run(23, "repair"),
            json!({"outcome": "failed", "cost_usd": null}),
        ),
        with(
            run(22, "verify"),
            json!({"side": "review", "outcome": "stopped", "host": null, "model": null, "cost_usd": 0.0}),
        ),
        run(21, "build"),
    ]
}

fn serve_runs(fake: &Fake, id: &str, runs: Vec<Value>) {
    fake.serve(
        &format!("/api/tickets/{id}/sessions"),
        json!({"ticket": id, "runs": runs}).to_string(),
    );
}

fn spend(d: &mut Value, jobs: u32, cost_jobs: u32, no_cost_jobs: u32, cost: f64) {
    d["spend"] = json!({"jobs": jobs, "cost_jobs": cost_jobs, "no_cost_jobs": no_cost_jobs, "cost_usd": cost});
}

/// t-49 with every kind of run, a job with no cost, and checks that ran without a session.
pub(super) fn with_runs(fake: &Fake) {
    served(fake, "t-49", |d| {
        spend(d, 4, 2, 1, 1.84);
        d["jobs_without_session"] = json!(7);
        d["checks_without_session"] = json!(7);
    });
    serve_runs(fake, "t-49", all_runs());
}

/// The texts drawn inside the element keyed `key`.
fn within(rt: &Runtime<State>, key: &str) -> Vec<String> {
    let [x, y, w, h] = rect(rt, key);
    on_screen(rt)
        .into_iter()
        .filter(|e| {
            let r = e.rect;
            r[0] >= x - 0.5
                && r[1] >= y - 0.5
                && r[0] + r[2] <= x + w + 0.5
                && r[1] + r[3] <= y + h + 0.5
        })
        .filter_map(|e| e.text.clone())
        .collect()
}

#[test]
fn decisions_of_a_ready_a_running_a_parked_a_merged_and_an_almost_empty_ticket() {
    let cases: [(&str, &[&str]); 5] = [
        ("t-55", &[]),
        ("t-44", &["D-44-2", "D-44-3"]),
        ("t-38", &["D-38-1"]),
        ("t-39", &[]),
        ("t-57", &[]),
    ];
    for size in [PHONE, MAC] {
        for (id, rulings) in cases {
            let fake = Arc::new(Fake::console());
            let mut rt = opened(&fake, size, id);
            turn(&mut rt, Tab::Decisions);
            assert_eq!(
                shows(&rt, "No decisions or threads yet."),
                rulings.is_empty(),
                "{id}: {:?}",
                texts(&rt)
            );
            for r in rulings {
                let said = within(&rt, &format!("decision-{r}"));
                let at = if *r == "D-44-3" {
                    1_796_203_600_000
                } else {
                    1_796_200_000_000
                };
                let who = format!("Decided by Flywheel · {}", crate::ui::when(at));
                assert!(
                    said.iter().any(|t| t.starts_with(&who)),
                    "{id} on {size:?}: {said:?}"
                );
            }
        }
    }
}

#[test]
fn show_the_question_opens_the_words_asked_in_place_and_only_where_there_are_some() {
    const ASKED: &str = "In what order does replay send the events, and how many at a time?";
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, size, "t-44");
        turn(&mut rt, Tab::Decisions);
        assert!(
            !has(&rt, "decision-ask-D-44-3"),
            "a ruling with no question has no control"
        );
        assert!(shows(&rt, "Show the question") && !has(&rt, "decision-asked-D-44-2"));
        click(&mut rt, "decision-ask-D-44-2");
        assert!(
            shows(&rt, "Hide the question") && shows(&rt, ASKED),
            "{:?}",
            texts(&rt)
        );
        assert!(
            rect(&rt, "decision-asked-D-44-2")[1] < rect(&rt, "decision-D-44-3")[1],
            "in place"
        );
        click(&mut rt, "decision-ask-D-44-2");
        assert!(!has(&rt, "decision-asked-D-44-2"));
    }
}

#[test]
fn the_threads_stand_under_the_rulings() {
    let fake = Arc::new(Fake::console());
    served(&fake, "t-38", |d| {
        d["threads"] = json!([{"topic": 7, "title": "Which merge wins?"}])
    });
    let mut rt = opened(&fake, PHONE, "t-38");
    turn(&mut rt, Tab::Decisions);
    assert!(rect(&rt, "ticket-decisions")[1] < rect(&rt, "ticket-thread-7")[1]);
}

#[test]
fn runs_of_a_ready_a_running_a_parked_a_merged_and_an_almost_empty_ticket() {
    // The runs served, the spend (jobs, with a cost, with none, dollars) and the cost line.
    type Case = (
        &'static str,
        Vec<Value>,
        (u32, u32, u32, f64),
        Option<&'static str>,
    );
    let going = || {
        with(
            run(24, "build"),
            json!({"ended_at": null, "cost_usd": null, "outcome": null}),
        )
    };
    let cases = || -> [Case; 5] {
        [
            (
                "t-55",
                vec![run(21, "plan")],
                (1, 1, 0, 1.84),
                Some("$1.84 so far"),
            ),
            ("t-44", vec![going()], (1, 0, 0, 0.0), None),
            (
                "t-38",
                all_runs(),
                (4, 2, 1, 1.84),
                Some("At least $1.84 so far"),
            ),
            (
                "t-39",
                vec![run(21, "build")],
                (1, 1, 0, 1.84),
                Some("$1.84 in all"),
            ),
            ("t-57", vec![], (0, 0, 0, 0.0), None),
        ]
    };
    for size in [PHONE, MAC] {
        for (id, runs, (jobs, cost_jobs, none, usd), line) in cases() {
            let fake = Arc::new(Fake::console());
            served(&fake, id, |d| spend(d, jobs, cost_jobs, none, usd));
            let keys: Vec<String> = runs
                .iter()
                .map(|r| format!("session-{}", r["id"]))
                .collect();
            serve_runs(&fake, id, runs);
            let mut rt = opened(&fake, size, id);
            turn(&mut rt, Tab::Runs);
            assert_eq!(shows(&rt, "No sessions yet."), keys.is_empty(), "{id}");
            assert!(
                keys.windows(2)
                    .all(|w| rect(&rt, &w[0])[1] < rect(&rt, &w[1])[1]),
                "{id}: newest first"
            );
            assert_eq!(
                has(&rt, "ticket-cost"),
                line.is_some(),
                "{id}: {:?}",
                texts(&rt)
            );
            assert_eq!(has(&rt, "ticket-spend"), line.is_some(), "{id}");
            if let Some(line) = line {
                assert!(shows(&rt, line), "{id} on {size:?}: {:?}", texts(&rt));
                assert!(rect(&rt, "ticket-cost")[1] < rect(&rt, "ticket-sessions")[1]);
                assert!(rect(&rt, "ticket-sessions")[1] < rect(&rt, "ticket-spend")[1]);
            }
        }
    }
}

#[test]
fn a_run_says_its_kind_and_time_then_only_what_yard_has() {
    let fake = Arc::new(Fake::console());
    with_runs(&fake);
    for size in [PHONE, MAC] {
        let mut rt = opened(&fake, size, "t-49");
        turn(&mut rt, Tab::Runs);
        let (hour, late) = (
            crate::ui::when(NOW - 60 * MIN),
            crate::ui::when(NOW - 12 * MIN),
        );
        let rows = [
            (
                24,
                "Review",
                "Running · 12 min",
                format!("box · claude-opus-5-5 · {late}"),
            ),
            (
                23,
                "Repair",
                "9 min",
                format!("Failed · box · claude-opus-5-5 · {hour}"),
            ),
            (
                22,
                "Verify review",
                "9 min",
                format!("Stopped · $0.00 · {hour}"),
            ),
            (
                21,
                "Build",
                "9 min",
                format!("box · claude-opus-5-5 · $1.84 · {hour}"),
            ),
        ];
        for (id, kind, took, quiet) in rows {
            let said = within(&rt, &format!("session-{id}"));
            for words in [kind, took, &quiet] {
                assert!(
                    said.iter().any(|t| t == words),
                    "run {id} on {size:?}: no {words:?} in {said:?}"
                );
            }
        }
        assert!(
            shows(&rt, "7 checks ran without a session"),
            "{:?}",
            texts(&rt)
        );
    }
    // Jobs without a session, the checks among them (null: the service does not say), the line. A
    // model job from before yard kept sessions is not called a check.
    let cases = [
        (1, json!(1), Some("1 check ran without a session")),
        (
            3,
            json!(2),
            Some("2 checks and 1 other job ran without a session"),
        ),
        (2, json!(0), Some("2 jobs ran without a session")),
        (2, Value::Null, Some("2 jobs ran without a session")),
        (0, json!(0), None),
    ];
    for (n, checks, words) in cases {
        served(&fake, "t-49", |d| {
            d["jobs_without_session"] = json!(n);
            d["checks_without_session"] = checks;
        });
        let mut rt = opened(&fake, PHONE, "t-49");
        turn(&mut rt, Tab::Runs);
        assert_eq!(has(&rt, "ticket-no-session"), words.is_some());
        assert!(words.is_none_or(|w| shows(&rt, w)), "{:?}", texts(&rt));
    }
}

#[test]
fn a_running_jobs_time_goes_on_and_an_ended_one_with_no_end_time_has_none() {
    let r: Run = serde_json::from_value(json!({"id": 1, "started_at": NOW})).unwrap();
    assert_eq!(
        runs::took(&r, NOW + 5 * MIN).as_deref(),
        Some("Running · 5 min")
    );
    assert_eq!(
        runs::took(&r, NOW + 65 * MIN).as_deref(),
        Some("Running · 1 h 5 min")
    );
    let r = Run {
        outcome: Some("failed".into()),
        ..r
    };
    assert_eq!(runs::took(&r, NOW), None);
}

#[test]
fn the_cost_line_the_quiet_line_and_spend_agree() {
    // (jobs, with a cost, with none, dollars, closed), the line, the quiet line, Spend.
    let cases = [
        (
            (3, 3, 0, 4.0, false),
            Some("$4.00 so far"),
            None,
            "3 jobs ended.",
        ),
        (
            (3, 3, 0, 4.0, true),
            Some("$4.00 in all"),
            None,
            "3 jobs ended.",
        ),
        (
            (5, 3, 2, 4.0, false),
            Some("At least $4.00 so far"),
            Some("2 jobs recorded no cost"),
            "5 jobs ended.",
        ),
        (
            (4, 3, 1, 4.0, true),
            Some("At least $4.00"),
            Some("1 job recorded no cost"),
            "4 jobs ended.",
        ),
        (
            (1, 0, 1, 0.0, false),
            Some("No cost recorded"),
            None,
            "1 job ended.",
        ),
        (
            (2, 0, 2, 0.0, true),
            Some("No cost recorded"),
            None,
            "2 jobs ended.",
        ),
        // One still running is not missing its cost, and a cost of zero is a cost.
        (
            (2, 1, 0, 0.0, false),
            Some("$0.00 so far"),
            None,
            "1 job ended.",
        ),
        ((1, 0, 0, 0.0, false), None, None, ""),
        ((0, 0, 0, 0.0, false), None, None, ""),
    ];
    for ((jobs, cost_jobs, none, usd, closed), line, quiet, spent) in cases {
        let fake = Arc::new(Fake::console());
        served(&fake, "t-49", |d| {
            spend(d, jobs, cost_jobs, none, usd);
            d["closed_at"] = if closed { json!(NOW) } else { Value::Null };
        });
        let mut rt = opened(&fake, PHONE, "t-49");
        turn(&mut rt, Tab::Runs);
        let case = format!("{jobs} jobs, {cost_jobs} with a cost, {none} with none");
        assert_eq!(has(&rt, "ticket-cost"), line.is_some(), "{case}");
        let Some(line) = line else {
            assert!(!has(&rt, "ticket-spend"), "{case}");
            continue;
        };
        let want: Vec<&str> = [Some(line), quiet].into_iter().flatten().collect();
        assert_eq!(within(&rt, "ticket-cost"), want, "{case}");
        assert!(shows(&rt, spent), "{case}: {:?}", texts(&rt));
    }
}

#[test]
fn a_console_older_than_the_missing_cost_count_never_overstates_the_cost() {
    let fake = Arc::new(Fake::console());
    served(&fake, "t-49", |d| {
        d["spend"] = json!({"jobs": 3, "cost_jobs": 1, "cost_usd": 2.0})
    });
    let mut rt = opened(&fake, PHONE, "t-49");
    turn(&mut rt, Tab::Runs);
    assert!(
        shows(&rt, "At least $2.00 so far") && shows(&rt, "2 jobs recorded no cost"),
        "{:?}",
        texts(&rt)
    );
}
