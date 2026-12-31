//! Tests of the ticket page's tabs, its Overview and its Activity.

use std::sync::Arc;

use rune::{Key, Runtime};
use serde_json::{Value, json};

use super::tests::{
    click, facts_order, home, opened, served, settled, shows, turn, with_phases, with_standouts,
};
use super::*;
use crate::client::Fetch;
use crate::fixtures::Fake;
use crate::fixtures::tickets::DETAILS;
use crate::ui_tests::{KEPT, MAC, PHONE, compare, has, on_screen, press, read, rect, texts, until};

/// The tab open on the page on top.
fn on(rt: &mut Runtime<State>) -> Option<Tab> {
    read(rt, |st| match st.top() {
        Screen::Ticket(t) => Some(t.tab),
        _ => None,
    })
}

fn frames(rt: &mut Runtime<State>, n: usize) {
    for _ in 0..n {
        rt.frame(1.0 / 60.0);
    }
}

/// Whether the elements keyed `keys` are drawn from the top down in that order.
fn stacked(rt: &Runtime<State>, keys: &[&str]) -> bool {
    keys.windows(2)
        .all(|w| rect(rt, w[0])[1] < rect(rt, w[1])[1])
}

/// A page scrolled by `dy` points, negative down.
fn wheel(rt: &mut Runtime<State>, dy: f32) {
    let [x, y, w, h] = rect(rt, "ticket-main");
    rt.wheel(x + w / 2.0, y + h / 2.0, dy);
    frames(rt, 30);
}

#[test]
fn overview_of_a_ready_a_running_a_parked_a_merged_and_an_almost_empty_ticket() {
    let cases: [(&str, &str, &[&str]); 5] = [
        (
            "t-55",
            "Ready",
            &["ticket-after", "ticket-problem", "ticket-details"],
        ),
        (
            "t-44",
            "Running",
            &[
                "ticket-after",
                "ticket-problem",
                "ticket-done-when",
                "ticket-builder",
                "ticket-details",
            ],
        ),
        (
            "t-38",
            "Parked",
            &["ticket-done-when", "ticket-builder", "ticket-details"],
        ),
        ("t-39", "Done", &["ticket-done-when", "ticket-details"]),
        ("t-57", "Held", &["ticket-text", "ticket-details"]),
    ];
    let all = [
        "ticket-after",
        "ticket-problem",
        "ticket-text",
        "ticket-done-when",
        "ticket-builder",
        "ticket-details",
    ];
    for size in [PHONE, MAC] {
        for (id, state, sections) in cases {
            let fake = Arc::new(Fake::console());
            let mut rt = opened(&fake, size, id);
            assert_eq!(on(&mut rt), Some(Tab::Overview), "{id} opens on Overview");
            let drawn: Vec<_> = all.into_iter().filter(|k| has(&rt, k)).collect();
            assert_eq!(drawn, sections, "{id} on {size:?}: {:?}", texts(&rt));
            assert!(stacked(&rt, sections), "{id} on {size:?}");
            assert_eq!(facts_order(&rt)[0], "State", "{id}");
            assert!(shows(&rt, state), "{id}: {:?}", texts(&rt));
            for w in sections.windows(2) {
                let (a, b) = (rect(&rt, w[0]), rect(&rt, w[1]));
                assert!(
                    b[1] - a[1] - a[3] >= 20.0 || w[0] == "ticket-builder",
                    "{id}: {w:?} are close"
                );
            }
            assert!(
                !has(&rt, "ticket-activity") && !has(&rt, "ticket-sessions"),
                "{id}: only the open tab is drawn"
            );
        }
    }
}

#[test]
fn activity_of_a_ready_a_running_a_parked_a_merged_and_an_almost_empty_ticket() {
    for size in [PHONE, MAC] {
        for id in ["t-55", "t-44", "t-38", "t-39", "t-57"] {
            let fake = Arc::new(Fake::console());
            fake.set_token(KEPT, Some("tok".into()));
            let d = crate::client::ticket::get(&*fake, KEPT, id)
                .unwrap()
                .expect(id);
            let mut rt = opened(&fake, size, id);
            turn(&mut rt, Tab::Activity);
            let phases: Vec<String> = (0..d.phases.len())
                .rev()
                .map(|i| format!("phase-{i}"))
                .collect();
            let keys: Vec<&str> = phases.iter().map(String::as_str).collect();
            assert!(
                keys.iter().all(|k| has(&rt, k)) && stacked(&rt, &keys),
                "{id} on {size:?}: newest first"
            );
            for (i, p) in d.phases.iter().enumerate() {
                assert_eq!(
                    has(&rt, &format!("phase-{i}-steps")),
                    p.starts_open(),
                    "{id}: {}",
                    p.name
                );
            }
            assert_eq!(
                has(&rt, "ticket-expand"),
                d.phases.iter().any(|p| !p.starts_open()),
                "{id}"
            );
            assert_eq!(
                shows(&rt, "No activity yet."),
                d.phases.is_empty() && d.steps.is_empty(),
                "{id}"
            );
        }
    }
}

#[test]
fn a_phase_with_a_problem_starts_open_and_its_steps_are_oldest_first() {
    let fake = Arc::new(Fake::console());
    let at = 1_796_200_000_000_i64;
    let phase = |name: &str, state: &str, kind: &str, out: Value| {
        json!({"name": name, "state": state, "from": at, "steps": [
            {"at": at, "source": "yard", "kind": "step", "text": format!("{name} began"), "stands_out": false},
            {"at": at, "source": "yard", "kind": kind, "text": format!("{name} ended"), "stands_out": out},
        ]})
    };
    served(&fake, "t-38", |d| {
        d["phases"] = json!([
            phase("Plan", "done", "step", json!(false)),
            phase("Build", "done", "failure", json!(true)),
            phase("Review", "done", "finding", json!("finding")),
            phase("Merge", "done", "park", json!(true)),
            phase("Check", "now", "step", json!(false)),
        ]);
    });
    for size in [PHONE, MAC] {
        let mut rt = opened(&fake, size, "t-38");
        turn(&mut rt, Tab::Activity);
        let open: Vec<bool> = (0..5)
            .map(|i| has(&rt, &format!("phase-{i}-steps")))
            .collect();
        assert_eq!(open, [false, true, true, true, true]);
        assert!(stacked(
            &rt,
            &["phase-4", "phase-3", "phase-2", "phase-1", "phase-0"]
        ));
        let y = |words: &str| {
            on_screen(&rt)
                .into_iter()
                .find(|e| e.text.as_deref() == Some(words))
                .unwrap()
                .rect[1]
        };
        assert!(y("Build began") < y("Build ended"));
    }
}

#[test]
fn unpark_and_answer_show_on_every_tab_and_work_there() {
    for size in [PHONE, MAC, (1100.0, 420.0)] {
        for tab in Tab::ALL {
            let fake = Arc::new(Fake::console());
            let mut rt = opened(&fake, size, "t-38");
            turn(&mut rt, tab);
            assert_eq!(on(&mut rt), Some(tab));
            assert!(
                has(&rt, "ticket-unpark") && has(&rt, "ticket-answer"),
                "{tab:?} on {size:?}"
            );
            click(&mut rt, "ticket-unpark");
            assert!(has(&rt, "ticket-sheet"), "{tab:?} on {size:?}");
        }
    }
}

#[test]
fn the_head_and_the_tabs_stay_while_the_content_scrolls() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, size, "t-44");
        let was = (
            rect(&rt, "ticket-title"),
            rect(&rt, "ticket-tabs"),
            rect(&rt, "ticket-after"),
        );
        wheel(&mut rt, -200.0);
        assert!(
            rect(&rt, "ticket-after")[1] < was.2[1],
            "{size:?}: the content scrolled"
        );
        assert_eq!(
            (rect(&rt, "ticket-title"), rect(&rt, "ticket-tabs")),
            (was.0, was.1),
            "{size:?}"
        );
        // Another tab starts at its top.
        turn(&mut rt, Tab::Activity);
        turn(&mut rt, Tab::Overview);
        frames(&mut rt, 5);
        assert_eq!(rect(&rt, "ticket-after")[1], was.2[1], "{size:?}");
    }
}

#[test]
fn in_a_window_too_short_the_title_and_status_scroll_away_and_the_tabs_stay() {
    let fake = Arc::new(Fake::console());
    with_phases(&fake);
    let mut rt = opened(&fake, (1100.0, 420.0), "t-38");
    frames(&mut rt, 5);
    let top = rect(&rt, "ticket-main")[1];
    assert!(rect(&rt, "ticket-title")[1] >= top, "it starts at the top");
    wheel(&mut rt, -5000.0);
    let [_, y, _, h] = rect(&rt, "ticket-title");
    assert!(y + h < top, "the title is scrolled off");
    let bar = rect(&rt, "ticket-tab-bar");
    assert!((bar[1] - top).abs() < 1.0, "the tabs {bar:?} stay at {top}");
    // The next tab starts at its content, the head still off.
    turn(&mut rt, Tab::Activity);
    frames(&mut rt, 5);
    let bar = rect(&rt, "ticket-tab-bar");
    assert!((bar[1] - top).abs() < 1.0, "the tabs {bar:?} stay at {top}");
    let first = rect(&rt, "ticket-activity")[1];
    assert!(
        first >= bar[1] + bar[3] && first < bar[1] + bar[3] + 40.0,
        "Activity starts at {first}"
    );
    // A taller window has them stay again.
    rt.set_viewport((1100.0, 1000.0), 2.0);
    frames(&mut rt, 10);
    assert!(rect(&rt, "ticket-title")[1] < rect(&rt, "ticket-main")[1]);
}

#[test]
fn a_short_window_drawn_scrolled() {
    let fake = Arc::new(Fake::console());
    with_phases(&fake);
    let mut rt = opened(&fake, (1100.0, 420.0), "t-38");
    frames(&mut rt, 5);
    wheel(&mut rt, -300.0);
    compare(&mut rt, "ticket-short-mac");
}

#[test]
fn the_open_tab_is_kept_for_each_ticket() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "t-38");
    turn(&mut rt, Tab::Runs);
    rt.update(|st, _| open(st, "t-44".into()));
    until(&mut rt, settled);
    assert_eq!(
        on(&mut rt),
        Some(Tab::Overview),
        "another ticket has its own"
    );
    click(&mut rt, "back");
    assert_eq!(on(&mut rt), Some(Tab::Runs));
    click(&mut rt, "back");
    rt.update(|st, _| open(st, "t-38".into()));
    until(&mut rt, settled);
    assert_eq!(on(&mut rt), Some(Tab::Runs), "opened again");
}

#[test]
fn a_decision_link_opens_decisions_and_a_run_pages_ticket_link_opens_runs() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, size);
        rt.update(|st, _| open_at(st, "t-38".into(), Some("D-38-1".into())));
        until(&mut rt, settled);
        frames(&mut rt, 10);
        assert_eq!(on(&mut rt), Some(Tab::Decisions));
        let (d, main) = (rect(&rt, "decision-D-38-1"), rect(&rt, "ticket-main"));
        assert!(
            d[1] >= main[1] && d[1] + d[3] <= main[1] + main[3],
            "{d:?} in {main:?}"
        );
        rt.update(|st, _| crate::ui::session::open(st, 12, None));
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Session(s) if !matches!(s.read, crate::ui::session::Read::Loading)),
        );
        click(&mut rt, "session-ticket");
        assert_eq!(on(&mut rt), Some(Tab::Runs));
        assert!(has(&rt, "ticket-sessions"));
    }
}

#[test]
fn the_tabs_work_by_keyboard_and_are_announced_as_tabs() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, MAC, "t-44");
    // Each tab's name and whether it is the selected one, as a screen reader is told.
    let selected = |rt: &Runtime<State>| -> Vec<(String, bool)> {
        let tree = rt.accessibility_tree();
        let keys: Vec<_> = on_screen(rt)
            .into_iter()
            .filter(|e| {
                e.role == "tab"
                    && e.key
                        .as_deref()
                        .is_some_and(|k| k.starts_with("ticket-tab-"))
            })
            .filter_map(|e| e.label)
            .collect();
        keys.into_iter()
            .map(|name| {
                let on = tree
                    .nodes
                    .iter()
                    .any(|(_, n)| n.label() == Some(&name) && n.is_selected() == Some(true));
                (name, on)
            })
            .collect()
    };
    let names = selected(&rt);
    assert_eq!(names.len(), 4);
    assert_eq!(names[0], ("Overview".into(), true));
    assert!(
        names[1].0 == "Activity 5"
            && names[2].0 == "Decisions 2"
            && names[1..].iter().all(|n| !n.1),
        "{names:?}"
    );
    assert!(
        on_screen(&rt)
            .iter()
            .any(|e| e.key.as_deref() == Some("ticket-tabs") && e.role == "tablist")
    );
    let focused = |rt: &Runtime<State>| {
        on_screen(rt)
            .into_iter()
            .find(|e| e.focused)
            .and_then(|e| e.key)
    };
    for _ in 0..80 {
        press(&mut rt, Key::Tab);
        if focused(&rt).is_some_and(|k| k.starts_with("ticket-tab-")) {
            break;
        }
    }
    assert_eq!(focused(&rt).as_deref(), Some("ticket-tab-overview"));
    for (key, tab) in [
        (Key::Right, Tab::Activity),
        (Key::Right, Tab::Decisions),
        (Key::Left, Tab::Activity),
        (Key::End, Tab::Runs),
        (Key::Home, Tab::Overview),
    ] {
        press(&mut rt, key.clone());
        frames(&mut rt, 2);
        assert_eq!(on(&mut rt), Some(tab), "{key:?}");
        assert_eq!(focused(&rt).as_deref(), Some(tab.key()), "{key:?}");
        assert_eq!(
            selected(&rt).iter().position(|t| t.1),
            Tab::ALL.iter().position(|t| *t == tab)
        );
    }
    // The row is one stop: Tab leaves it.
    press(&mut rt, Key::Tab);
    assert!(!focused(&rt).is_some_and(|k| k.starts_with("ticket-tab-")));
}

#[test]
fn a_tab_with_nothing_in_it_stays_with_no_count_and_says_so() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "t-57");
    for (tab, words) in [
        (Tab::Activity, "No activity yet."),
        (Tab::Decisions, "No decisions or threads yet."),
        (Tab::Runs, "No sessions yet."),
    ] {
        let e = on_screen(&rt)
            .into_iter()
            .find(|e| e.key.as_deref() == Some(tab.key()))
            .unwrap();
        assert_eq!(e.label.as_deref(), Some(tab.name()));
        turn(&mut rt, tab);
        assert!(shows(&rt, words), "{:?}", texts(&rt));
    }
}

#[test]
fn for_the_builder_holds_the_other_sections_in_order_folded() {
    let fake = Arc::new(Fake::console());
    served(&fake, "t-44", |d| {
        d["sections"] = json!([{"title": "For the builder", "text": "Read the lease."}, {"title": "Out of scope", "text": "The CLI."}]);
    });
    let mut rt = opened(&fake, PHONE, "t-44");
    assert!(!shows(&rt, "Read the lease.") && !shows(&rt, "Out of scope"));
    click(&mut rt, "ticket-builder");
    let shown = texts(&rt);
    let place = |words: &str| {
        shown
            .iter()
            .position(|t| t == words)
            .unwrap_or_else(|| panic!("no {words} in {shown:?}"))
    };
    assert!(
        place("Read the lease.") < place("Out of scope")
            && place("Out of scope") < place("The CLI.")
    );
    assert_eq!(shown.iter().filter(|t| *t == "For the builder").count(), 1);
    click(&mut rt, "ticket-builder");
    assert!(!shows(&rt, "Read the lease."));
}

#[test]
fn the_summary_stands_under_what_changes_only_without_an_after_this() {
    let fake = Arc::new(Fake::console());
    served(&fake, "t-44", |d| {
        d["summary"] = json!("The short of it.");
        d["after"] = json!("Leases come back.");
    });
    let rt = opened(&fake, PHONE, "t-44");
    assert!(
        shows(&rt, "What changes")
            && shows(&rt, "Leases come back.")
            && !shows(&rt, "The short of it.")
    );
    served(&fake, "t-44", |d| {
        d["summary"] = json!("The short of it.");
        d["after"] = Value::Null;
    });
    let rt = opened(&fake, PHONE, "t-44");
    assert!(shows(&rt, "What changes") && shows(&rt, "The short of it."));
}

#[test]
fn text_with_none_of_the_headings_shows_whole_and_with_only_done_when_its_lead_is_left_out() {
    let fake = Arc::new(Fake::console());
    let body = |done: Value| {
        move |d: &mut Value| {
            d["intro"] = json!("Why it is.\n\n## Notes\n\nA note.");
            d["sections"] = json!([{"title": "Notes", "text": "A note."}]);
            d["done_when"] = done;
        }
    };
    served(&fake, "t-57", body(json!([])));
    let rt = opened(&fake, PHONE, "t-57");
    assert!(
        shows(&rt, "Why it is.") && shows(&rt, "Notes") && shows(&rt, "A note."),
        "{:?}",
        texts(&rt)
    );
    assert!(!has(&rt, "ticket-builder") && !shows(&rt, "Problem"));
    served(&fake, "t-57", body(json!(["it works"])));
    let rt = opened(&fake, PHONE, "t-57");
    assert!(
        shows(&rt, "it works") && has(&rt, "ticket-builder"),
        "{:?}",
        texts(&rt)
    );
    assert!(
        !shows(&rt, "Why it is.") && !shows(&rt, "A note."),
        "{:?}",
        texts(&rt)
    );
}

#[test]
fn a_named_heading_with_nothing_under_it_still_counts_as_there() {
    let fake = Arc::new(Fake::console());
    for (field, empty) in [
        ("after", json!("")),
        ("problem", json!("")),
        ("has_done_when", json!(true)),
    ] {
        served(&fake, "t-57", |d| {
            d["summary"] = json!("The short of it.");
            d["intro"] = json!("Why it is.\n\n## Notes\n\nA note.");
            d["sections"] = json!([{"title": "Notes", "text": "A note."}]);
            d[field] = empty;
        });
        let mut rt = opened(&fake, PHONE, "t-57");
        assert!(
            !shows(&rt, "Why it is.") && !shows(&rt, "A note."),
            "{field}: {:?}",
            texts(&rt)
        );
        // Only an After this drops the summary, and nothing is drawn for an empty section.
        assert_eq!(shows(&rt, "The short of it."), field != "after", "{field}");
        assert_eq!(has(&rt, "ticket-after"), field != "after", "{field}");
        assert!(
            !has(&rt, "ticket-problem") && !has(&rt, "ticket-done-when"),
            "{field}"
        );
        click(&mut rt, "ticket-builder");
        assert!(
            shows(&rt, "Notes") && shows(&rt, "A note."),
            "{field}: {:?}",
            texts(&rt)
        );
    }
}

/// The words of the Priority row, and whether there is one.
fn priority(rt: &Runtime<State>) -> Option<String> {
    if !has(rt, "ticket-priority") {
        return None;
    }
    let [x, y, w, h] = rect(rt, "ticket-priority");
    let inside = |r: [f32; 4]| r[0] >= x - 0.5 && r[1] >= y - 0.5 && r[0] < x + w && r[1] < y + h;
    on_screen(rt)
        .into_iter()
        .filter(|e| inside(e.rect))
        .find_map(|e| e.text)
}

#[test]
fn details_says_why_a_ticket_is_urgent_and_shows_normal() {
    let with = |own: &str, effective: &str, why: Value, fixes: bool, from: Value| {
        let fake = Arc::new(Fake::console());
        served(&fake, "t-55", |d| {
            d["priority"] = json!(own);
            d["priority_effective"] = json!(effective);
            d["priority_why"] = why;
            d["fixes_main"] = json!(fixes);
            d["priority_from"] = from;
        });
        opened(&fake, PHONE, "t-55")
    };
    let said = |rt: Runtime<State>| priority(&rt);
    let why = json!("the gate is red");
    // Its own reason goes first, then the mark, then the ticket that waits.
    assert_eq!(
        said(with("urgent", "urgent", why, true, json!("t-52"))).as_deref(),
        Some("Urgent: the gate is red")
    );
    assert_eq!(
        said(with("normal", "urgent", Value::Null, true, json!("t-52"))).as_deref(),
        Some("Urgent: fixes main")
    );
    assert_eq!(
        said(with("urgent", "urgent", Value::Null, false, Value::Null)).as_deref(),
        Some("Urgent")
    );
    assert_eq!(
        said(with("normal", "normal", Value::Null, false, Value::Null)).as_deref(),
        Some("Normal")
    );
    let mut rt = with("normal", "urgent", Value::Null, false, json!("t-52"));
    assert_eq!(priority(&rt).as_deref(), Some("Urgent: t-52 waits for it"));
    let start = std::time::Instant::now();
    while rt.accessibility_action_by_role("link", "t-52", rune::rune_a11y::Action::Click, None)
        != Ok(true)
    {
        assert!(start.elapsed().as_secs() < 10, "no t-52 link");
        rt.frame(1.0 / 60.0);
    }
    frames(&mut rt, 1);
    until(&mut rt, settled);
    assert!(read(
        &mut rt,
        |st| matches!(st.top(), Screen::Ticket(t) if t.id == "t-52")
    ));
}

/// The row and the list's "urgent" chip agree on every ticket both reads hold.
#[test]
fn the_priority_row_agrees_with_the_lists_chip() {
    let fake = Fake::console();
    fake.set_token(KEPT, Some("tok".into()));
    let list = crate::client::tickets::get(&fake, KEPT).unwrap();
    let mut urgent = 0;
    for (id, _, _) in DETAILS {
        let d = crate::client::ticket::get(&fake, KEPT, id)
            .unwrap()
            .expect(id);
        if let Some(row) = list.iter().find(|r| r.id == *id) {
            assert_eq!(d.urgent().is_some(), row.urgent(), "{id}");
            urgent += usize::from(row.urgent());
        }
    }
    assert!(urgent > 0, "a fixture is urgent");
}

#[test]
fn a_finding_in_a_done_phase_draws_its_card_on_activity_only() {
    let fake = Arc::new(Fake::console());
    with_standouts(&fake);
    let mut rt = opened(&fake, PHONE, "t-38");
    assert!(!shows(&rt, "Unused import in the poll"));
    turn(&mut rt, Tab::Activity);
    assert!(shows(&rt, "Unused import in the poll"));
}
