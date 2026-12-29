//! The totals under a run page's title (console-api.md, Sessions): how the run ended and how long
//! it took, its cost, its commands and how many failed, and its tokens with the share read from
//! cache. They are counted from the events the page holds. A total that isn't known is left out,
//! never shown as 0.

use rune::{El, row, text};
use rune_kit::Kit;
use serde_json::Value;

use super::number;
use crate::client::sessions::{Event, Log};
use crate::ui::system_page::span;

/// The totals' words, in order; empty when nothing is known.
pub(super) fn words(log: &Log, now: i64) -> Vec<String> {
    let cost = log.run.cost_usd.map(|c| format!("${c:.2}"));
    [
        ended(log, now),
        cost,
        commands(&log.events),
        tokens(&log.events),
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub(super) fn line(log: &Log, now: i64, k: &Kit) -> Option<El> {
    let words = words(log, now);
    let line = || {
        text(words.join(" · "))
            .font(k.ty.ui_medium)
            .color(k.c.text_base)
            .wrap()
            .grow(1.0)
            .min_w(0.0)
    };
    (!words.is_empty()).then(|| row().key("session-totals").w_full().pt(4.0).child(line()))
}

/// "Done · 9 min", in the Runs tab's words. A run with no outcome (an activation) has its time
/// alone, and one that goes on says "Running" and the time so far.
fn ended(log: &Log, now: i64) -> Option<String> {
    let r = &log.run;
    let word = match r.outcome.as_deref() {
        Some("done") => Some("Done"),
        Some("failed") => Some("Failed"),
        Some("stopped") => Some("Stopped"),
        _ if r.ended_at.is_none() => Some("Running"),
        _ => None,
    };
    // A job that ended while its run has no end written has no time to give.
    let end = r.ended_at.or_else(|| r.outcome.is_none().then_some(now));
    let took = r.started_at.zip(end).map(|(from, to)| span(to - from));
    let words: Vec<String> = word.map(str::to_owned).into_iter().chain(took).collect();
    (!words.is_empty()).then(|| words.join(" · "))
}

/// How many failed is said only when every command says whether it did.
fn commands(events: &[Event]) -> Option<String> {
    let tools = || events.iter().filter(|e| e.kind == "tool");
    let n = tools().count();
    if n == 0 {
        return None;
    }
    let mut words = format!(
        "{} command{}",
        grouped(n as u64),
        if n == 1 { "" } else { "s" }
    );
    let told: Option<Vec<bool>> = tools()
        .map(|e| e.meta.get("failed").and_then(Value::as_bool))
        .collect();
    match told.map(|told| told.into_iter().filter(|f| *f).count()) {
        None => {}
        Some(0) => words.push_str(", none failed"),
        Some(failed) => words.push_str(&format!(", {} failed", grouped(failed as u64))),
    }
    Some(words)
}

/// The four kinds of `usage` added up. `call1_usage` is the first call's share of the same
/// tokens, so it is not added. A kind that any `usage` event leaves out isn't known, nor is a
/// total or a share that needs it.
fn tokens(events: &[Event]) -> Option<String> {
    let sum = |name: &str| {
        let counts = events
            .iter()
            .filter(|e| e.kind == "usage")
            .map(|e| number(&e.meta, name));
        counts
            .collect::<Option<Vec<u64>>>()?
            .into_iter()
            .reduce(u64::saturating_add)
    };
    let add = |counts: &[Option<u64>]| {
        let known = counts.iter().copied().collect::<Option<Vec<u64>>>()?;
        known.into_iter().reduce(u64::saturating_add)
    };
    let [input, output, read, write] = ["input", "output", "cache_read", "cache_write"].map(sum);
    let all = add(&[input, output, read, write])
        .map(|all| format!("{} token{}", grouped(all), if all == 1 { "" } else { "s" }));
    let share = read
        .zip(add(&[input, read, write]).filter(|side| *side > 0))
        .map(|(read, side)| format!("{:.0}% read from cache", read as f64 * 100.0 / side as f64));
    let words: Vec<String> = all.into_iter().chain(share).collect();
    (!words.is_empty()).then(|| words.join(", "))
}

/// "95,000".
pub(super) fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const START: i64 = 1_765_380_000_000;
    const MIN: i64 = 60_000;

    fn log(run: Value, events: Vec<Value>) -> Log {
        let mut whole = json!({"id": 1, "started_at": START});
        whole
            .as_object_mut()
            .unwrap()
            .extend(run.as_object().unwrap().clone());
        let events: Vec<Value> = events
            .into_iter()
            .enumerate()
            .map(|(n, mut e)| {
                e["n"] = json!(n);
                e
            })
            .collect();
        serde_json::from_value(json!({"run": whole, "events": events})).unwrap()
    }

    fn tool(meta: Value) -> Value {
        json!({"kind": "tool", "meta": meta})
    }

    fn usage(meta: Value) -> Value {
        json!({"kind": "usage", "meta": meta})
    }

    #[test]
    fn an_ended_run_gives_every_total() {
        let events = vec![
            tool(json!({"failed": true})),
            tool(json!({"failed": false})),
            json!({"kind": "call1_usage", "meta": {"input": 500, "cache_read": 0, "cache_write": 3000}}),
            usage(json!({"input": 1000, "output": 600, "cache_read": 45000, "cache_write": 3000})),
            usage(json!({"input": 200, "output": 200, "cache_read": 50000, "cache_write": 0})),
        ];
        let run = json!({"ended_at": START + 9 * MIN, "outcome": "done", "cost_usd": 1.8});
        assert_eq!(
            words(&log(run, events), 0),
            [
                "Done · 9 min",
                "$1.80",
                "2 commands, 1 failed",
                "100,000 tokens, 96% read from cache"
            ]
        );
    }

    #[test]
    fn a_running_run_says_so_with_the_time_so_far() {
        let l = log(json!({}), vec![tool(json!({"failed": false}))]);
        assert_eq!(
            words(&l, START + 4 * MIN),
            ["Running · 4 min", "1 command, none failed"]
        );
        assert_eq!(words(&l, START + 65 * MIN)[0], "Running · 1 h 5 min");
        assert_eq!(
            words(&log(json!({"started_at": null}), vec![]), START),
            ["Running"]
        );
    }

    #[test]
    fn the_outcome_is_said_in_the_runs_tabs_words_and_left_out_when_there_is_none() {
        let said = |outcome: Value| {
            words(
                &log(
                    json!({"ended_at": START + 2 * MIN, "outcome": outcome}),
                    vec![],
                ),
                0,
            )
        };
        assert_eq!(said(json!("failed")), ["Failed · 2 min"]);
        assert_eq!(said(json!("stopped")), ["Stopped · 2 min"]);
        assert_eq!(
            said(Value::Null),
            ["2 min"],
            "an activation has its time alone"
        );
        // Its job ended with no end written: how long it took isn't known.
        assert_eq!(
            words(&log(json!({"outcome": "stopped"}), vec![]), START + MIN),
            ["Stopped"]
        );
    }

    #[test]
    fn what_is_not_known_is_left_out() {
        let ended = || json!({"ended_at": START + MIN, "outcome": "done"});
        let of = |events| words(&log(ended(), events), 0)[1..].to_vec();
        assert!(of(vec![]).is_empty(), "no cost, commands or tokens");
        assert!(of(vec![json!({"kind": "call1_usage", "meta": {"input": 5}})]).is_empty());
        assert!(of(vec![usage(json!({}))]).is_empty());
        assert_eq!(
            of(vec![tool(json!({"name": "Bash"}))]),
            ["1 command"],
            "whether it failed isn't known"
        );
        let zeros = json!({"input": 0, "output": 7, "cache_read": 0, "cache_write": 0});
        assert_eq!(
            of(vec![usage(zeros)]),
            ["7 tokens"],
            "no input side, no share"
        );
    }

    #[test]
    fn failures_are_counted_only_when_every_command_says_whether_it_failed() {
        let of = |events| commands(&log(json!({}), events).events).unwrap();
        let unsaid = || tool(json!({"name": "Bash"}));
        assert_eq!(
            of(vec![tool(json!({"failed": false})), unsaid()]),
            "2 commands"
        );
        assert_eq!(
            of(vec![tool(json!({"failed": true})), unsaid()]),
            "2 commands"
        );
    }

    #[test]
    fn tokens_and_their_share_are_given_only_when_every_count_they_need_is_known() {
        let of = |events| tokens(&log(json!({}), events).events);
        let whole =
            || usage(json!({"input": 100, "output": 10, "cache_read": 300, "cache_write": 0}));
        assert_eq!(
            of(vec![whole()]).unwrap(),
            "410 tokens, 75% read from cache"
        );
        assert_eq!(
            of(vec![usage(json!({"input": 100, "cache_read": 50}))]),
            None,
            "cache_write isn't known"
        );
        assert_eq!(of(vec![usage(json!({"output": 1200}))]), None);
        let no_write = usage(json!({"input": 100, "output": 10, "cache_read": 300}));
        assert_eq!(of(vec![whole(), no_write]), None, "one event lacks a count");
        // The share does not need the output.
        let no_output = usage(json!({"input": 100, "cache_read": 300, "cache_write": 0}));
        assert_eq!(of(vec![whole(), no_output]).unwrap(), "75% read from cache");
    }

    #[test]
    fn the_reviewers_calls_add_nothing() {
        let counts =
            json!({"input": 100, "output": 10, "cache_read": 300, "cache_write": 0, "cost": 0.5});
        let events = vec![
            usage(counts.clone()),
            json!({"kind": "reviewer_usage", "meta": counts}),
        ];
        assert_eq!(
            tokens(&log(json!({}), events).events).unwrap(),
            "410 tokens, 75% read from cache"
        );
    }

    #[test]
    fn numbers_are_grouped() {
        assert_eq!(
            [0, 999, 1000, 1_234_567].map(grouped),
            ["0", "999", "1,000", "1,234,567"]
        );
    }
}
