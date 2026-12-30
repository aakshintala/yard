use std::sync::Arc;

use rune::{Key, Runtime};
use serde_json::json;

use super::super::command::tests::{
    EDIT, fold_group, hit, ran, said, serve, toggle as toggle_command, tool,
};
use super::super::tests::{ENDED, expanded, frames, inside, last, opened, page, shows, ticked};
use super::*;
use crate::fixtures::Fake;
use crate::ui_tests::{PHONE, WIDE, compare, has, press, read, rect, texts};

const START: i64 = 1_765_380_600_000;
const MIN: i64 = 60_000;

/// A log of `events`, each its kind, the minute it was written and its `failed`.
fn log(run: Value, events: &[(&str, i64, bool)]) -> Log {
    let mut whole = json!({"id": 1, "started_at": START});
    whole
        .as_object_mut()
        .unwrap()
        .extend(run.as_object().unwrap().clone());
    let events = events.iter().enumerate().map(|(n, (kind, min, failed))| {
        json!({"n": n, "at": START + min * MIN, "kind": kind, "meta": {"failed": failed}})
    });
    serde_json::from_value(json!({"run": whole, "events": events.collect::<Vec<_>>()})).unwrap()
}

/// The numbers of what `log` lists: a group's together.
fn listed(log: &Log) -> Vec<Vec<i64>> {
    let numbers = |item| match item {
        Item::One(e) => vec![e.n],
        Item::Commands(g) => g.commands.iter().map(|e| e.n).collect(),
    };
    items(&log.events).into_iter().map(numbers).collect()
}

/// The words of each group's line, `now` being that minute.
fn lines(log: &Log, now: i64) -> Vec<String> {
    let groups = items(&log.events)
        .into_iter()
        .filter_map(|item| match item {
            Item::Commands(g) => Some(g.words(&log.run, START + now * MIN)),
            Item::One(_) => None,
        });
    groups
        .map(|(count, failed, took)| {
            [Some(count), failed, took]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(", ")
        })
        .collect()
}

fn ended(min: i64) -> Value {
    json!({"ended_at": START + min * MIN, "outcome": "done"})
}

#[test]
fn commands_with_no_listed_event_between_them_are_one_group() {
    let l = log(
        ended(30),
        &[
            ("said", 0, false),
            ("tool", 1, false),
            ("said", 2, false),
            ("tool", 3, false),
            ("usage", 4, false),
            ("tool", 5, true),
            ("call1_usage", 6, false),
            ("tool", 7, false),
            ("usage", 8, false),
            ("compacted", 12, false),
            ("tool", 13, true),
            ("tool", 14, true),
            ("end", 20, false),
        ],
    );
    assert_eq!(
        listed(&l),
        [
            vec![0],
            vec![1],
            vec![2],
            vec![3, 5, 7],
            vec![9],
            vec![10, 11],
            vec![12]
        ]
    );
    // From the first command to the next listed event, not to the usage after the last command.
    assert_eq!(
        lines(&l, 99)[1..],
        ["3 commands, 1 failed, 9 min", "2 commands, 2 failed, 7 min"]
    );
    assert_eq!(
        (holding(&l, 7), holding(&l, 1), holding(&l, 0)),
        (Some(3), None, None)
    );
}

#[test]
fn the_reviewers_events_are_left_out_and_end_no_group() {
    let events = [
        ("tool", 1, false),
        ("permission", 2, false),
        ("reviewer_usage", 2, false),
        ("tool", 3, false),
        ("permission", 4, false),
        ("reviewer_usage", 5, false),
    ];
    let l = log(ended(11), &events);
    assert_eq!(listed(&l), [[0, 3]]);
    assert_eq!(lines(&l, 99), ["2 commands, 10 min"]);
}

#[test]
fn a_run_with_no_messages_is_one_group() {
    let l = log(
        ended(4),
        &[("tool", 0, false), ("tool", 1, false), ("tool", 2, false)],
    );
    assert_eq!(listed(&l), [[0, 1, 2]]);
    assert_eq!(lines(&l, 99), ["3 commands, 4 min"]);
    assert!(items(&[]).is_empty());
}

#[test]
fn events_with_the_same_time_keep_their_order() {
    let l = log(
        ended(1),
        &[
            ("tool", 0, false),
            ("tool", 0, false),
            ("said", 0, false),
            ("tool", 0, false),
        ],
    );
    assert_eq!(listed(&l), [vec![0, 1], vec![2], vec![3]]);
}

#[test]
fn a_running_runs_last_group_counts_to_now_through_the_usage_after_it() {
    let commands = [
        ("tool", 1, false),
        ("tool", 2, false),
        ("usage", 3, false),
        ("call1_usage", 3, false),
    ];
    let l = log(json!({}), &commands);
    assert_eq!(lines(&l, 6), ["2 commands, 5 min"]);
    assert_eq!(lines(&l, 9), ["2 commands, 8 min"]);
}

#[test]
fn an_ended_runs_last_group_counts_to_its_end_and_has_no_time_when_that_is_not_known() {
    let commands = [("tool", 1, false), ("tool", 2, true), ("usage", 3, false)];
    assert_eq!(
        lines(&log(ended(11), &commands), 99),
        ["2 commands, 1 failed, 10 min"]
    );
    assert_eq!(
        lines(&log(json!({"outcome": "stopped"}), &commands), 99),
        ["2 commands, 1 failed"]
    );
}

#[test]
fn a_group_whose_first_or_next_event_has_no_time_has_none() {
    let mut l = log(
        ended(9),
        &[("tool", 1, false), ("tool", 2, false), ("said", 3, false)],
    );
    l.events[2].at = None;
    assert_eq!(lines(&l, 99), ["2 commands"]);
    l.events[2].at = Some(START);
    l.events[0].at = None;
    assert_eq!(lines(&l, 99), ["2 commands"]);
}

fn bash(n: i64, command: &str, failed: bool) -> Value {
    tool(
        n,
        "Bash",
        &json!({ "command": command }).to_string(),
        &format!("{command} said"),
        failed,
        0,
    )
}

/// A run read as a conversation, its events a minute apart.
fn conversation() -> Vec<Value> {
    let mut events = vec![
        said(0),
        tool(
            1,
            "Edit",
            EDIT,
            "The file src/parser.rs has been updated.",
            false,
            0,
        ),
        bash(2, "cargo test parser", true),
        json!({"run": 21, "n": 3, "kind": "usage", "text": "", "meta": {}}),
        bash(4, "cargo fmt", false),
        said(5),
        tool(
            6,
            "Read",
            r#"{"file_path":"src/parser.rs"}"#,
            "let n = 2;",
            false,
            0,
        ),
        said(7),
        bash(8, "cargo test parser", false),
        bash(9, "git diff", false),
        said(10),
    ];
    for (n, e) in events.iter_mut().enumerate() {
        e["at"] = json!(START + n as i64 * MIN);
    }
    events
}

fn draws(size: (f32, f32), name: &str) {
    let fake = Arc::new(Fake::console());
    serve(&fake, "", ENDED, &conversation());
    let mut rt = opened(&fake, size, 21, true);
    frames(&mut rt);
    compare(&mut rt, name);
}

#[test]
fn a_folded_page_draws_on_the_phone() {
    draws(PHONE, "session-folded-390");
}

#[test]
fn a_folded_page_draws_wide() {
    draws(WIDE, "session-folded-1200");
}

fn label(rt: &Runtime<State>, key: &str) -> Option<String> {
    rt.elements()
        .into_iter()
        .find(|e| e.path.ends_with(key))
        .and_then(|e| e.label)
}

#[test]
fn a_group_is_a_named_button_that_the_keyboard_opens_to_a_row_for_each_command() {
    let mut rt = ran(&conversation());
    assert_eq!(
        label(&rt, "group-1").as_deref(),
        Some("3 commands, 1 failed, 4 min")
    );
    assert_eq!(label(&rt, "group-8").as_deref(), Some("2 commands, 2 min"));
    assert!(
        !has(&rt, "group-6") && has(&rt, "command-6"),
        "a lone command is its own row"
    );
    let rows = |rt: &Runtime<State>| {
        ["command-1", "command-2", "command-4", "command-8"].map(|key| has(rt, key))
    };
    assert_eq!(
        (expanded(&rt, "group-1"), rows(&rt)),
        (Some(false), [false; 4])
    );

    let focused = |rt: &Runtime<State>| {
        rt.elements()
            .iter()
            .any(|e| e.focused && e.path.ends_with("group-1"))
    };
    for _ in 0..30 {
        if focused(&rt) {
            break;
        }
        press(&mut rt, Key::Tab);
    }
    assert!(focused(&rt), "Tab reaches it");
    press(&mut rt, Key::Text(" ".into()));
    frames(&mut rt);
    assert_eq!(
        (expanded(&rt, "group-1"), rows(&rt)),
        (Some(true), [true, true, true, false])
    );
    assert_eq!(
        expanded(&rt, "command-1"),
        Some(false),
        "its commands are folded"
    );
    press(&mut rt, Key::Text(" ".into()));
    frames(&mut rt);
    assert_eq!(
        (expanded(&rt, "group-1"), rows(&rt)),
        (Some(false), [false; 4])
    );

    let click = rune::rune_a11y::Action::Click;
    assert_eq!(
        rt.accessibility_action_by_role("button", "2 commands, 2 min", click, None),
        Ok(true)
    );
    frames(&mut rt);
    assert_eq!(expanded(&rt, "group-8"), Some(true));
}

#[test]
fn a_search_hit_in_a_folded_group_opens_the_group_and_the_row_and_marks_it() {
    let mut events: Vec<Value> = (0..40).map(said).collect();
    events.extend((40..60).map(|n| bash(n, &format!("echo {n}"), false)));
    events.extend((60..90).map(said));
    events.extend((90..92).map(|n| bash(n, "ls", false)));
    let mut rt = hit(55, &events);
    assert_eq!(
        (expanded(&rt, "group-40"), expanded(&rt, "group-90")),
        (Some(true), Some(false))
    );
    assert!(shows(&rt, "echo 55 said"), "{:?}", texts(&rt));
    assert_eq!(
        (expanded(&rt, "command-55"), expanded(&rt, "command-54")),
        (Some(true), Some(false))
    );
    assert!(inside(&rt, "event-55"), "{:?}", rect(&rt, "event-55"));
    assert_eq!(read(&mut rt, |st| page(st).unwrap().mark), Some(55));
    let (marked, other) = (rect(&rt, "command-55"), rect(&rt, "command-54"));
    assert!(
        marked[0] > other[0],
        "the mark's fill sets it in: {marked:?} {other:?}"
    );
}

/// Run 21 going on, with `events`, on the phone at its end.
fn running(events: &[Value]) -> (Arc<Fake>, Runtime<State>) {
    let fake = Arc::new(Fake::console());
    serve(&fake, "", None, events);
    let mut rt = opened(&fake, PHONE, 21, true);
    frames(&mut rt);
    (fake, rt)
}

/// The refresh that brings `events`.
fn refreshed(fake: &Fake, rt: &mut Runtime<State>, after: i64, events: &[Value]) {
    serve(fake, &format!("?after={after}"), None, events);
    let to = events.last().unwrap()["n"].as_i64().unwrap();
    ticked(rt, |s| last(s) == to);
    frames(rt);
}

/// Turns the wheel over the events by `by`; negative goes down.
fn wheel(rt: &mut Runtime<State>, by: f32) {
    let [x, y, w, h] = rect(rt, "session-events");
    rt.wheel(x + w / 2.0, y + h / 2.0, by);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
}

#[test]
fn a_refresh_keeps_folds_and_the_readers_place_and_follows_the_end_only_from_it() {
    for higher in [false, true] {
        let mut events: Vec<Value> = (0..80).map(said).collect();
        for n in [10, 11, 30, 31, 78, 79] {
            events[n as usize] = bash(n, &format!("echo {n}"), false);
        }
        let (fake, mut rt) = running(&events);
        assert!(inside(&rt, "group-78"), "a running run opens at its end");
        fold_group(&mut rt, 78);
        rt.update(|_, tx| tx.scroll_into_view("group-10"));
        frames(&mut rt);
        fold_group(&mut rt, 10);
        toggle_command(&mut rt, 11);
        if !higher {
            wheel(&mut rt, -9000.0);
        }
        let before = rect(&rt, "group-10");
        refreshed(
            &fake,
            &mut rt,
            79,
            &[
                bash(80, "echo 80", false),
                said(81),
                bash(82, "ls", false),
                bash(83, "ls", false),
            ],
        );
        let open = [
            "group-10",
            "command-10",
            "command-11",
            "group-30",
            "group-78",
            "group-82",
        ]
        .map(|key| expanded(&rt, key));
        assert_eq!(
            open,
            [
                Some(true),
                Some(false),
                Some(true),
                Some(false),
                Some(true),
                Some(false)
            ]
        );
        assert!(
            has(&rt, "command-80"),
            "it joined the last group, which was open"
        );
        assert!(label(&rt, "group-78").unwrap().starts_with("3 commands"));
        assert_eq!(
            inside(&rt, "group-82"),
            !higher,
            "the end is followed only from the end"
        );
        if higher {
            assert_eq!(rect(&rt, "group-10"), before);
        }
    }
}

/// A run whose last event is a lone command of `lines` lines, open.
fn reading(lines: usize) -> (Arc<Fake>, Runtime<State>) {
    let mut events: Vec<Value> = (0..40).map(said).collect();
    events.push(bash(
        40,
        &format!("cat <<EOF{}", "\na line".repeat(lines)),
        false,
    ));
    // What it cost, which is not listed, stands between it and the next.
    events.push(
        json!({"run": 21, "n": 41, "at": START + 41, "kind": "usage", "text": "", "meta": {}}),
    );
    let (fake, mut rt) = running(&events);
    toggle_command(&mut rt, 40);
    (fake, rt)
}

#[test]
fn a_command_that_joins_an_open_lone_one_leaves_it_open_and_in_its_place() {
    // Its line is in view; its line has gone above the view; it is below the view.
    for up in [300.0, 60.0, 2000.0] {
        let (fake, mut rt) = reading(80);
        wheel(&mut rt, -9000.0);
        if up == 300.0 {
            rt.update(|_, tx| tx.scroll_into_view("command-40"));
            frames(&mut rt);
        } else {
            wheel(&mut rt, if up == 2000.0 { 9000.0 } else { up });
        }
        let places = |rt: &Runtime<State>| (rect(rt, "event-40"), rect(rt, "event-39"));
        let (row, message) = places(&rt);
        let view = rect(&rt, "session-events");
        match up {
            300.0 => assert!(inside(&rt, "command-40")),
            60.0 => assert!(row[1] < view[1]),
            _ => assert!(row[1] > view[1] + view[3]),
        }
        refreshed(&fake, &mut rt, 41, &[bash(42, "ls", false)]);
        assert_eq!(
            ["group-40", "command-40", "command-42"].map(|key| expanded(&rt, key)),
            [Some(true), Some(true), Some(false)]
        );
        if up == 2000.0 {
            assert_eq!(places(&rt).1, message, "what the reader sees doesn't move");
        } else {
            let held = places(&rt).0;
            assert!(
                (held[1] - row[1]).abs() < 0.5,
                "scrolled up by {up}: {held:?} {row:?}"
            );
        }
        // Once formed it folds and opens like any other. `click` would first send the page to its end.
        let name = label(&rt, "group-40").unwrap();
        assert_eq!(
            rt.accessibility_action_by_role("button", &name, rune::rune_a11y::Action::Click, None),
            Ok(true)
        );
        frames(&mut rt);
        assert_eq!(
            (expanded(&rt, "group-40"), has(&rt, "command-40")),
            (Some(false), false)
        );
    }
}

#[test]
fn a_command_that_joins_an_open_lone_one_is_followed_when_the_end_was_in_view() {
    let (fake, mut rt) = reading(80);
    wheel(&mut rt, -9000.0);
    refreshed(&fake, &mut rt, 41, &[bash(42, "ls", false)]);
    assert_eq!(expanded(&rt, "command-40"), Some(true));
    assert!(inside(&rt, "command-42"), "{:?}", rect(&rt, "command-42"));
    refreshed(&fake, &mut rt, 42, &[said(43)]);
    assert!(inside(&rt, "event-43"), "and goes on being followed");
}

#[test]
fn a_command_that_joins_a_folded_lone_one_makes_a_folded_group() {
    let mut events: Vec<Value> = (0..40).map(said).collect();
    events.push(bash(40, "ls", false));
    let (fake, mut rt) = running(&events);
    assert!(has(&rt, "command-40") && !has(&rt, "group-40"));
    refreshed(&fake, &mut rt, 40, &[bash(41, "pwd", false)]);
    assert_eq!(
        (expanded(&rt, "group-40"), has(&rt, "command-40")),
        (Some(false), false)
    );
    assert!(inside(&rt, "group-40"));
}
