use std::sync::Arc;

use rune::{GesturePhase, Runtime, TouchPhase, WheelEvent};
use serde_json::{Value, json};

use super::*;
use crate::client::Fetch;
use crate::fixtures::Fake;
use crate::fixtures::needs_you::NEEDS_YOU;
use crate::ui_tests::{
    KEPT, PHONE, WIDE, compare, has, home_settled, kept, read, rect, runtime, texts, until,
};

const OK: &str = r#"{"ok":true,"text":"Dismissed 2 alerts","dismissed":2}"#;

/// The console's Needs you with two more alerts after 215, so Select has three to choose from.
fn three_alerts(fake: &Fake) {
    let mut needs: Value = serde_json::from_str(NEEDS_YOU).unwrap();
    let topics = needs["topics"].as_array_mut().unwrap();
    let alert = topics.iter().find(|t| t["id"] == 215).unwrap().clone();
    for (id, title) in [(216, "t-61 has waited 3 hours for a lane"), (217, "Fiber's main is red")] {
        let mut more = alert.clone();
        more["id"] = id.into();
        more["title"] = title.into();
        more["label"] = title.into();
        topics.push(more);
    }
    fake.serve("/api/needs-you", needs.to_string());
}

fn settled(st: &State) -> bool {
    home_settled(st) && dismissing_id(st).is_some()
}

/// Needs you: opened over Home on the phone; on the Mac, the main column Home's read draws.
fn needs(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    three_alerts(fake);
    fake.set_token(KEPT, Some("tok".into()));
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    if size == PHONE {
        rt.update(|st, _| {
            let owed = st.screens.iter().find_map(|(_, s)| match s {
                Screen::Home(h) => match &h.read {
                    Read::Ready(l) => Some((l.needs.clone()?.topics, l.nav.clone())),
                    _ => None,
                },
                _ => None,
            });
            let (owed, nav) = owed.unwrap();
            super::super::open_place(st, Screen::Needs(Needs::new(owed, nav)));
        });
    }
    until(&mut rt, settled);
    assert!(has(&rt, "needs-list"), "{:?}", texts(&rt));
    rt
}

fn click(rt: &mut Runtime<State>, key: &str) {
    assert!(has(rt, key), "no {key}: {:?}", texts(rt));
    rt.click(key);
    rt.frame(1.0 / 60.0);
}

fn sent(fake: &Fake) -> Vec<Value> {
    fake.written()
        .into_iter()
        .filter(|(_, url, _)| url.ends_with("/api/needs-you/dismiss"))
        .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
        .collect()
}

fn landed(rt: &mut Runtime<State>, fake: &Fake, n: usize) {
    let fake_sent = || sent(fake).len();
    until(rt, |st| {
        fake_sent() == n && dismissing_id(st).is_some_and(|_| !sending(st))
    });
}

fn sending(st: &State) -> bool {
    st.screens.iter().any(|(_, s)| match s {
        Screen::Needs(n) => !n.dismiss.sending.is_empty(),
        Screen::Home(h) => !h.dismiss.sending.is_empty(),
        _ => false,
    })
}

fn open_row(st: &State) -> Option<u64> {
    st.screens.iter().find_map(|(_, s)| match s {
        Screen::Needs(n) => n.dismiss.swipe.open_row().map(|(id, _)| *id),
        _ => None,
    })
}

fn home_open_row(st: &State) -> Option<u64> {
    st.screens.iter().find_map(|(_, s)| match s {
        Screen::Home(h) => h.dismiss.swipe.open_row().map(|(id, _)| *id),
        _ => None,
    })
}

/// A finger drawn left across row 215.
fn swipe_left(rt: &mut Runtime<State>) {
    let [x, y, w, h] = rect(rt, "swipe-215");
    let (from, at) = (x + w - 20.0, y + h / 2.0);
    rt.touch(1, TouchPhase::Started, from, at, 0.0);
    for n in 1..=6 {
        rt.touch(1, TouchPhase::Moved, from - 30.0 * n as f32, at, 0.05 * n as f64);
        rt.frame(0.05);
    }
    rt.touch(1, TouchPhase::Ended, from - 180.0, at, 0.35);
    rt.frame(0.0);
    rt.settle_all();
    rt.frame(1.0 / 60.0);
}

/// Two fingers drawn left on the Mac's trackpad over row 215.
fn trackpad_left(rt: &mut Runtime<State>) {
    let [x, y, w, h] = rect(rt, "owed-215");
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    let ev = |dx: f32, phase| WheelEvent::new(dx, 0.0).at(x, y).phase(phase).precise(true);
    rt.wheel_event(ev(-10.0, GesturePhase::Began));
    rt.wheel_event(ev(-30.0, GesturePhase::Moved));
    rt.wheel_event(ev(-30.0, GesturePhase::Moved));
    rt.wheel_event(ev(0.0, GesturePhase::Ended));
    rt.frame(0.0);
    rt.settle_all();
    rt.frame(1.0 / 60.0);
}

#[test]
fn a_row_carries_no_dismiss_and_a_question_has_no_swipe() {
    let fake = Arc::new(Fake::console());
    let rt = needs(&fake, PHONE);
    assert!(has(&rt, "swipe-215") && has(&rt, "owed-215"));
    assert!(!has(&rt, "swipe-2") && !has(&rt, "swipe-1"), "a question has no swipe");
    assert!(!has(&rt, "dismiss-215") && !has(&rt, "dismiss-alerts"));
    assert!(has(&rt, "needs-select"));
}

#[test]
fn a_row_swiped_left_shows_dismiss_and_sends_it_alone() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    swipe_left(&mut rt);
    assert_eq!(read(&mut rt, open_row), Some(215), "{:?}", texts(&rt));
    compare(&mut rt, "needs-swiped");
    fake.answer_writes(200, OK);
    click(&mut rt, "swipe-215-action-dismiss");
    landed(&mut rt, &fake, 1);
    assert_eq!(sent(&fake), [json!({"topics": [215]})]);
    assert!(has(&rt, "dismissed-215") && !has(&rt, "swipe-215"));
    // After a second the row leaves, though the list still holds it until yardd's next read.
    rt.frame(1.1);
    until(&mut rt, |st| !sending(st));
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "dismissed-215") && !has(&rt, "owed-215"), "{:?}", texts(&rt));
}

#[test]
fn a_mac_trackpad_swipe_shows_dismiss() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, WIDE);
    trackpad_left(&mut rt);
    assert_eq!(read(&mut rt, home_open_row), Some(215));
    compare(&mut rt, "needs-swiped-mac");
    // A vertical scroll over the row opens nothing.
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, WIDE);
    let [x, y, w, h] = rect(&rt, "owed-215");
    let ev = |phase| WheelEvent::new(0.0, -40.0).at(x + w / 2.0, y + h / 2.0).phase(phase).precise(true);
    rt.wheel_event(ev(GesturePhase::Began));
    rt.wheel_event(ev(GesturePhase::Ended));
    rt.frame(1.0 / 60.0);
    assert_eq!(read(&mut rt, home_open_row), None);
}

#[test]
fn a_refused_swipe_closes_and_says_so_under_the_title() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    swipe_left(&mut rt);
    fake.answer_writes(400, r#"{"ok":false,"error":"topic 215 is not an alert"}"#);
    click(&mut rt, "swipe-215-action-dismiss");
    landed(&mut rt, &fake, 1);
    assert_eq!(read(&mut rt, open_row), None);
    assert!(has(&rt, "row-line-215") && has(&rt, "swipe-215"), "{:?}", texts(&rt));
    assert!(texts(&rt).iter().any(|t| t.starts_with("Not sent")));
}

/// Moves when the rows showing "Dismissed" leave to clock time `at`.
fn shown_until(rt: &mut Runtime<State>, at: f64) {
    rt.update(move |st, _| {
        for (_, s) in &mut st.screens {
            if let Screen::Needs(Needs { dismiss: d, .. }) | Screen::Home(Home { dismiss: d, .. }) = s {
                d.shown.iter_mut().for_each(|(_, t)| *t = at);
            }
        }
    });
}

fn select_two(rt: &mut Runtime<State>) {
    click(rt, "needs-select");
    assert!(has(rt, "needs-done") && !has(rt, "needs-select"));
    assert!(has(rt, "select-215") && has(rt, "select-216") && has(rt, "select-217"));
    click(rt, "select-215");
    click(rt, "select-217");
}

#[test]
fn select_dismisses_the_chosen_rows_in_one_write() {
    for (size, name) in [(PHONE, "needs-select"), (WIDE, "needs-select-mac")] {
        let fake = Arc::new(Fake::console());
        let mut rt = needs(&fake, size);
        click(&mut rt, "needs-select");
        // A question has no circle and does nothing when tapped.
        assert!(!has(&rt, "select-2") && !has(&rt, "select-1") && has(&rt, "owed-2"));
        assert!(!has(&rt, "swipe-215"), "no swipe while selecting");
        assert!(has(&rt, "select-bar") && !has(&rt, "home-bar"), "the bar replaces the tabs");
        click(&mut rt, "owed-2");
        assert!(has(&rt, "needs-list") && has(&rt, "needs-done"), "{:?}", texts(&rt));
        click(&mut rt, "needs-done");
        select_two(&mut rt);
        assert!(texts(&rt).contains(&"Dismiss 2".to_owned()));
        compare(&mut rt, name);
        fake.answer_writes(200, OK);
        click(&mut rt, "dismiss-chosen");
        landed(&mut rt, &fake, 1);
        assert_eq!(sent(&fake), [json!({"topics": [215, 217]})]);
        assert!(has(&rt, "dismissed-215") && has(&rt, "dismissed-217"));
        assert!(has(&rt, "select-216"), "the mode lasts while they show");
        // The drawing waits on what animates, so the second is held while it draws.
        shown_until(&mut rt, f64::MAX);
        compare(&mut rt, &format!("{name}-dismissed"));
        assert!(has(&rt, "dismissed-215") && has(&rt, "needs-done"));
        shown_until(&mut rt, 0.0);
        rt.frame(1.0 / 60.0);
        until(&mut rt, |st| !sending(st));
        assert!(!has(&rt, "dismissed-215") && !has(&rt, "dismissed-217"));
        assert!(has(&rt, "needs-select") && has(&rt, "swipe-216"), "the mode ends");
        assert!(!has(&rt, "select-bar"));
    }
}

#[test]
fn dismiss_is_disabled_with_none_chosen_and_select_all_chooses_every_alert() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    click(&mut rt, "needs-select");
    assert!(texts(&rt).contains(&"Dismiss".to_owned()));
    rt.click("dismiss-chosen");
    rt.frame(1.0 / 60.0);
    assert!(sent(&fake).is_empty(), "disabled with none chosen");
    click(&mut rt, "select-all");
    assert!(texts(&rt).contains(&"Dismiss 3".to_owned()));
    click(&mut rt, "select-216");
    assert!(texts(&rt).contains(&"Dismiss 2".to_owned()), "a tap clears its circle");
}

#[test]
fn a_refused_batch_keeps_the_mode_and_its_choice_to_retry() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    select_two(&mut rt);
    fake.answer_writes(400, r#"{"ok":false,"error":"topic 217 is not an alert"}"#);
    click(&mut rt, "dismiss-chosen");
    landed(&mut rt, &fake, 1);
    assert!(has(&rt, "select-line") && has(&rt, "needs-done"), "{:?}", texts(&rt));
    assert!(texts(&rt).contains(&"Dismiss 2".to_owned()));
    fake.answer_writes(200, OK);
    click(&mut rt, "dismiss-chosen");
    landed(&mut rt, &fake, 2);
    assert_eq!(sent(&fake)[1], json!({"topics": [215, 217]}));
    assert!(!has(&rt, "select-line"));
}
