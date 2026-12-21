//! Placeholder screens and the back actions that return from them.

use std::sync::Arc;

use rune::Runtime;
use rune::prefs::Prefs;

use crate::fixtures::Fake;
use crate::ui::stub::Stub;
use crate::ui::{self, Screen, State};
use crate::ui_tests::*;

fn open_stub(rt: &mut Runtime<State>, name: &'static str) {
    rt.update(move |st, _| ui::push(st, Screen::Stub(Stub::new(name))));
    rt.frame(1.0 / 60.0);
}

pub(crate) fn shown_stub(rt: &mut Runtime<State>) -> Option<String> {
    read(rt, |st| match st.top() {
        Screen::Stub(s) => Some(s.name.clone()),
        _ => None,
    })
}

#[test]
fn back_returns_to_the_screen_that_opened_the_stub() {
    let mut rt = home_ready(PHONE);
    open_stub(&mut rt, "Settings");
    assert!(has(&rt, "stub") && !has(&rt, "home"));
    assert!(texts(&rt).contains(&"Settings".to_owned()));
    assert!(texts(&rt).contains(&"Not built yet".to_owned()));
    tap(&mut rt, "back");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "home") && !has(&rt, "stub"));
    assert!(has(&rt, "channel-general"), "Home keeps its read");
    assert_eq!(read(&mut rt, State::depth), 1);
}

#[test]
fn two_stubs_deep_back_goes_one_step_at_a_time() {
    let mut rt = home_ready(PHONE);
    open_stub(&mut rt, "A channel");
    open_stub(&mut rt, "A thread");
    assert_eq!(shown_stub(&mut rt).as_deref(), Some("A thread"));
    assert_eq!(read(&mut rt, State::depth), 3);
    tap(&mut rt, "back");
    rt.frame(1.0 / 60.0);
    assert_eq!(shown_stub(&mut rt).as_deref(), Some("A channel"));
    assert!(has(&rt, "back"), "Home is under it");
    tap(&mut rt, "back");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "home") && !has(&rt, "stub"));
    // At the bottom, back does nothing.
    rt.update(|st, _| ui::back(st));
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "home"));
    assert_eq!(read(&mut rt, State::depth), 1);
}

#[test]
fn a_stub_draws_its_name_and_a_way_back() {
    let mut rt = home_ready(PHONE);
    open_stub(&mut rt, "Settings");
    assert!(has(&rt, "back"));
    compare(&mut rt, "stub-phone");
}

#[test]
fn a_stub_with_nothing_under_it_has_no_back() {
    let mut rt = runtime(&Arc::new(Fake::console()), Prefs::memory(), PHONE);
    rt.update(|st, _| ui::reset(st, Screen::Stub(Stub::new("Settings"))));
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "stub") && !has(&rt, "back"));
    assert!(texts(&rt).contains(&"Settings".to_owned()));
    assert!(texts(&rt).contains(&"Not built yet".to_owned()));
}

#[test]
fn a_replayed_edge_swipe_pops_one_screen() {
    let mut rt = home_ready(PHONE);
    open_stub(&mut rt, "A channel");
    open_stub(&mut rt, "A thread");
    // From the left edge across half the width, as Rune's own swipe test.
    rt.touch(1, rune::TouchPhase::Started, 5.0, 320.0, 0.0);
    rt.touch(1, rune::TouchPhase::Moved, 105.0, 320.0, 0.4);
    rt.frame(0.4);
    rt.touch(1, rune::TouchPhase::Moved, 205.0, 320.0, 0.8);
    rt.frame(0.4);
    rt.touch(1, rune::TouchPhase::Ended, 205.0, 320.0, 1.0);
    rt.frame(0.2);
    assert_eq!(shown_stub(&mut rt).as_deref(), Some("A channel"));
    assert_eq!(read(&mut rt, State::depth), 2);
}
