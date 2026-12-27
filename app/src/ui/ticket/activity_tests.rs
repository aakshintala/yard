//! Tests of where the Activity tab puts its times and words.

use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};

use super::tests::{click, opened, turn};
use super::*;
use crate::access_tests::SIZES;
use crate::fixtures::Fake;
use crate::fixtures::tickets::DETAILS;
use crate::ui_tests::{MAC, PHONE, has, on_screen, rect, texts};

/// 2 Dec 2026 08:26 UTC.
const AT: i64 = 1_796_200_000_000;
/// The midnight between 2 and 3 Dec 2026, UTC.
const MIDNIGHT: i64 = 1_796_256_000_000;
const MIN: i64 = 60_000;

fn step(at: i64, text: &str) -> Value {
    json!({"at": at, "source": "yard", "kind": "step", "text": text, "stands_out": false})
}

/// t-38's Activity, its read changed by `edit`.
fn activity(size: (f32, f32), edit: impl FnOnce(&mut Value)) -> Runtime<State> {
    let fake = Arc::new(Fake::console());
    let mut d: Value =
        serde_json::from_str(DETAILS.iter().find(|(t, _, _)| *t == "t-38").unwrap().1).unwrap();
    edit(&mut d);
    fake.serve("/api/tickets/t-38", d.to_string());
    let mut rt = opened(&fake, size, "t-38");
    turn(&mut rt, Tab::Activity);
    rt
}

/// The box of the text reading exactly `words`.
fn at(rt: &Runtime<State>, words: &str) -> [f32; 4] {
    on_screen(rt)
        .into_iter()
        .find(|e| e.text.as_deref() == Some(words))
        .unwrap_or_else(|| panic!("no {words}: {:?}", texts(rt)))
        .rect
}

fn right(r: [f32; 4]) -> f32 {
    r[0] + r[2]
}

/// One step of each kind, a minute apart, in a phase that holds them all.
fn every_kind(d: &mut Value) {
    d["phases"] = json!([{"name": "Review", "state": "done", "from": AT, "to": AT + 13 * MIN, "outcome": "one finding", "steps": [
        step(AT + MIN, "The review was asked for"),
        {"at": AT + 2 * MIN, "source": "yard", "kind": "failure", "text": "The gate failed", "stands_out": true, "run": 12},
        {"at": AT + 3 * MIN, "source": "yard", "kind": "park", "text": "Parked: the job failed twice", "stands_out": true},
        {"at": AT + 4 * MIN, "source": "yard", "kind": "finding", "text": "Unused import", "stands_out": "finding",
         "finding": {"severity": "p2", "file": "app/src/ui.rs", "text": "Unused import in the poll", "resolution": null}},
        {"at": AT + 5 * MIN, "source": "flywheel", "kind": "decision", "stands_out": true, "post": {"text": "Keep going"}, "reason": "the flake is known"}
    ]}]);
}

#[test]
fn an_open_finding_is_not_labelled_resolved() {
    let rt = activity(PHONE, |d| {
        every_kind(d);
        d["phases"][0]["steps"][3]["finding"]["resolution"] = "Open".into();
    });
    let words = texts(&rt);
    assert!(words.iter().any(|s| s == "Open"), "{words:?}");
    assert!(!words.iter().any(|s| s == "Resolved: Open"), "{words:?}");
}

#[test]
fn every_time_stands_at_one_right_edge_and_every_step_starts_under_the_phases_name() {
    for size in [PHONE, MAC] {
        let rt = activity(size, every_kind);
        let phase = at(&rt, "2 Dec 08:26 · 13 min");
        for time in ["08:27", "08:28", "08:29", "08:30", "08:31"] {
            let r = at(&rt, time);
            assert!(
                (right(r) - right(phase)).abs() < 0.5,
                "{time} on {size:?}: {r:?} {phase:?}"
            );
        }
        let name = at(&rt, "Review");
        assert!(
            (at(&rt, "one finding")[0] - name[0]).abs() < 0.5,
            "{size:?}"
        );
        for (words, time) in [
            ("The review was asked for", "08:27"),
            ("The gate failed", "08:28"),
            ("Parked: the job failed twice", "08:29"),
        ] {
            let (w, t) = (at(&rt, words), at(&rt, time));
            assert!(
                (w[0] - name[0]).abs() < 0.5,
                "{words} on {size:?}: {w:?} {name:?}"
            );
            assert!(
                t[0] >= right(w) && t[1] < w[1] + w[3],
                "{words} on {size:?}: {w:?} {t:?}"
            );
        }
        for key in ["step-0-3", "step-0-4"] {
            let row = rect(&rt, key);
            assert!(
                (row[0] - name[0]).abs() < 0.5,
                "{key} on {size:?}: {row:?} {name:?}"
            );
        }
        assert!(has(&rt, "step-log-0-1"), "{size:?}");
    }
}

#[test]
fn a_phase_past_midnight_dates_itself_and_the_first_step_of_the_new_day_alone() {
    for size in [PHONE, MAC] {
        let rt = activity(size, |d| {
            d["phases"] = json!([{"name": "Build", "state": "now", "from": MIDNIGHT - 10 * MIN, "steps": [
                step(MIDNIGHT - 5 * MIN, "Began"),
                step(MIDNIGHT + 4 * MIN, "Went on"),
                step(MIDNIGHT + 10 * MIN, "Ended"),
            ]}]);
        });
        let [_, top, _, h] = rect(&rt, "ticket-activity");
        let times: Vec<String> = on_screen(&rt)
            .into_iter()
            .filter(|e| e.rect[1] >= top && e.rect[1] < top + h)
            .filter_map(|e| e.text)
            .filter(|t| t.contains(':'))
            .collect();
        assert_eq!(
            times,
            ["2 Dec 23:50", "23:55", "3 Dec 00:04", "00:10"],
            "{size:?}"
        );
    }
}

#[test]
fn a_long_outcome_is_cut_after_two_lines_folded_and_shows_whole_open() {
    let long = "The review found that the poll keeps an import it no longer uses. ".repeat(8);
    for size in [PHONE, MAC] {
        let mut rt = activity(size, |d| {
            d["phases"] = json!([
                {"name": "Plan", "state": "done", "from": AT, "to": AT, "outcome": "planned", "steps": [step(AT, "Planned")]},
                {"name": "Review", "state": "done", "from": AT, "to": AT, "outcome": long, "steps": [step(AT, "Reviewed")]},
            ]);
        });
        click(&mut rt, "phase-0");
        let one = at(&rt, "planned")[3];
        let folded = at(&rt, long.as_str())[3];
        assert!(
            (folded - 2.0 * one).abs() < 1.0,
            "{size:?}: {folded} against a line of {one}"
        );
        click(&mut rt, "phase-1");
        rt.frame(1.0 / 60.0);
        let open = rt
            .elements()
            .into_iter()
            .find(|e| e.text.as_deref() == Some(long.as_str()))
            .unwrap();
        assert!(
            open.rect[3] > 2.0 * one + 1.0 && !open.text_cut,
            "{size:?}: {:?}",
            open.rect
        );
    }
}

#[test]
fn a_ticket_with_no_phases_a_running_phase_and_a_phase_under_a_minute_show_their_times() {
    for size in [PHONE, MAC] {
        let rt = activity(size, |d| {
            d["phases"] = json!([]);
            d["steps"] = json!([
                {"at": AT, "text": "Filed", "state": "done"},
                {"at": AT + 4 * MIN, "text": "Claimed", "state": "done"},
            ]);
        });
        assert!(
            (right(at(&rt, "2 Dec 08:26")) - right(at(&rt, "08:30"))).abs() < 0.5,
            "{size:?}"
        );

        let rt = activity(size, |d| {
            d["phases"] = json!([
                {"name": "Plan", "state": "done", "from": AT, "to": AT + 40_000, "steps": [step(AT, "Planned")]},
                {"name": "Build", "state": "now", "from": AT + MIN, "steps": [step(AT + 2 * MIN, "Began")]},
            ]);
        });
        let under = at(&rt, "2 Dec 08:26 · <1 min");
        assert!(
            (right(under) - right(at(&rt, "2 Dec 08:27"))).abs() < 0.5,
            "{size:?}"
        );
        assert!(
            on_screen(&rt)
                .into_iter()
                .any(|e| e.label.as_deref() == Some("2 Dec 08:26, under a minute")),
            "{size:?}: {:?}",
            on_screen(&rt)
                .into_iter()
                .filter_map(|e| e.label)
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn an_open_phase_cuts_no_words_at_the_largest_text_size() {
    for size in [PHONE, MAC] {
        let mut rt = activity(size, every_kind);
        rt.set_system_text_scale(SIZES[2]);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        let drawn: Vec<_> = rt.elements();
        let phase = drawn
            .iter()
            .find(|e| e.key.as_deref() == Some("phase-0"))
            .unwrap()
            .rect;
        for words in [
            "Review",
            "2 Dec 08:26 · 13 min",
            "one finding",
            "The review was asked for",
            "08:27",
            "The gate failed",
            "Log",
            "Parked: the job failed twice",
            "P2",
            "app/src/ui.rs",
            "Unused import in the poll",
            "Open",
            "Flywheel: Keep going",
            "the flake is known",
            "08:31",
        ] {
            let e = drawn
                .iter()
                .find(|e| e.text.as_deref() == Some(words))
                .expect(words);
            assert!(!e.text_cut, "{words} is cut on {size:?}");
            let inside = e.rect[0] >= phase[0] - 0.5 && right(e.rect) <= right(phase) + 0.5;
            assert!(inside, "{words} on {size:?}: {:?} past {phase:?}", e.rect);
        }
    }
}

/// console-api.md, "Activity's times": a time never wraps, the widest one included.
#[test]
fn the_widest_time_stays_on_one_line_inside_its_row_at_the_largest_text_size() {
    // 30 May 2026 08:26 UTC, 186 days before `AT`.
    let from = AT - 186 * 24 * 60 * MIN;
    for size in [PHONE, MAC] {
        let mut rt = activity(size, |d| {
            d["phases"] = json!([{"name": "Review", "state": "done", "from": from, "to": from + 59 * MIN, "steps": [step(from + MIN, "Began")]}]);
        });
        click(&mut rt, "phase-0");
        rt.set_system_text_scale(SIZES[2]);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        let phase = rect(&rt, "phase-0");
        let (long, short) = (at(&rt, "30 May 08:26 · 59 min"), at(&rt, "08:27"));
        // The clock alone is one line of the same font.
        assert!(
            (long[3] - short[3]).abs() < 0.5,
            "{size:?}: {long:?} {short:?}"
        );
        assert!(
            long[0] >= phase[0] - 0.5 && right(long) <= right(phase) + 0.5,
            "{size:?}: {long:?} past {phase:?}"
        );
        assert!((right(long) - right(short)).abs() < 0.5, "{size:?}");
    }
}
