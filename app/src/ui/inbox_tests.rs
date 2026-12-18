//! Inbox opens from the tab when Home's reads have not all landed (console-api.md, Inbox).

use std::sync::Arc;

use super::{Screen, home};
use crate::fixtures::Fake;
use crate::ui_tests::{KEPT, PHONE, kept, read, runtime, until};

#[test]
fn inbox_asked_for_while_home_is_still_reading_opens_when_the_read_lands() {
    let mut rt = runtime(&Arc::new(Fake::console()), kept(KEPT), PHONE);
    rt.update(|st, _| home::refresh(st));
    // The read is out and has not landed: Home is Loading, there is no Needs you to open.
    rt.update(|st, _| home::open_needs(st));
    assert!(!read(&mut rt, |st| matches!(st.top(), Screen::Needs(_))));
    until(&mut rt, |st| matches!(st.top(), Screen::Needs(_)));
}

#[test]
fn another_tab_chosen_while_home_reads_is_not_replaced_by_inbox() {
    let mut rt = runtime(&Arc::new(Fake::console()), kept(KEPT), PHONE);
    rt.update(|st, _| home::refresh(st));
    rt.update(|st, _| home::open_needs(st));
    rt.update(|st, _| home::cancel_inbox(st));
    until(&mut rt, |st| !home::reading(st));
    assert!(!read(&mut rt, |st| matches!(st.top(), Screen::Needs(_))));
}

#[test]
fn settings_opened_while_home_reads_is_not_replaced_by_inbox() {
    let mut rt = runtime(&Arc::new(Fake::console()), kept(KEPT), PHONE);
    rt.update(|st, _| home::refresh(st));
    rt.update(|st, _| home::open_needs(st));
    rt.update(|st, _| super::settings::open(st));
    until(&mut rt, |st| !home::reading(st));
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Settings(_))));
}

#[test]
fn search_opened_while_home_reads_is_not_replaced_by_inbox() {
    let mut rt = runtime(&Arc::new(Fake::console()), kept(KEPT), PHONE);
    rt.update(|st, _| home::refresh(st));
    rt.update(|st, _| home::open_needs(st));
    rt.update(|st, _| super::search::open(st));
    until(&mut rt, |st| !home::reading(st));
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Search(_))));
}
