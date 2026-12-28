use std::sync::Arc;

use rune::Runtime;

use super::super::direct::tests as direct;
use super::super::tests::{EVAL, channel, many, opened};
use super::super::{Read, Screen, State, tick, top_shown};
use crate::fixtures::Fake;
use crate::ui_tests::{MAC, PHONE, WIDE, has, rect, tap, until};

const OLDER: &str = "/api/topics?work=eval&state=any&order=started&before=6";
/// An iPad, laid out as an iPhone is.
const IPAD: (f32, f32) = (834.0, 1194.0);

/// The eval channel's `n` threads, newest page and the one before `before`.
fn serve(fake: &Fake, n: i64) {
    let threads = many(n);
    fake.serve(EVAL, crate::fixtures::topics::page(&threads, "work=eval"));
    fake.serve(
        OLDER,
        crate::fixtures::topics::page(&threads, "work=eval&before=6"),
    );
}

fn frames(rt: &mut Runtime<State>) {
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
}

/// Waits for the open page's newest read.
fn fresh(rt: &mut Runtime<State>) {
    until(rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.fresh.is_none()))
    });
    frames(rt);
}

/// All 35 threads of the eval channel, read.
fn eval(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    serve(fake, 35);
    let mut rt = opened(fake, size, "channel-eval");
    rt.update(|st, _| top_shown(st));
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.rows.len() == 35))
    });
    frames(&mut rt);
    rt
}

fn leave(rt: &mut Runtime<State>) {
    rt.update(|st, _| crate::ui::back(st));
    frames(rt);
}

/// Chooses the eval channel again, and says what its first frame holds.
fn back_to_eval(rt: &mut Runtime<State>) -> (bool, usize) {
    tap(rt, "channel-eval");
    rt.frame(1.0 / 60.0);
    channel(rt, |c| (matches!(c.read, Read::Ready), c.rows.len()))
}

fn scroll_up(rt: &mut Runtime<State>, size: (f32, f32)) {
    for _ in 0..3 {
        rt.wheel(size.0 - 195.0, 400.0, 400.0);
        rt.frame(1.0 / 60.0);
    }
    frames(rt);
}

/// A thread drawn well inside the list, and where.
fn read_at(rt: &Runtime<State>) -> (String, f32) {
    (1..=35)
        .map(|i| format!("entry-{i}"))
        .find(|k| has(rt, k) && rect(rt, k)[1] > 200.0)
        .map(|k| {
            let y = rect(rt, &k)[1];
            (k, y)
        })
        .expect("a thread on screen")
}

fn asked(fake: &Fake, url: &str) -> usize {
    fake.asked().iter().filter(|u| u.ends_with(url)).count()
}

#[test]
fn a_reader_scrolled_up_returns_to_the_same_thread_with_the_older_pages() {
    for size in [PHONE, IPAD, MAC] {
        let fake = Arc::new(Fake::console());
        let mut rt = eval(&fake, size);
        scroll_up(&mut rt, size);
        let (key, y) = read_at(&rt);
        leave(&mut rt);
        let reads = asked(&fake, EVAL);
        assert_eq!(back_to_eval(&mut rt), (true, 35), "{size:?}");
        fresh(&mut rt);
        assert_eq!(asked(&fake, EVAL), reads + 1, "{size:?}: read at once");
        assert_eq!(channel(&mut rt, |c| (c.rows.len(), c.next_before)), (35, None));
        assert!((rect(&rt, &key)[1] - y).abs() < 1.0, "{size:?}: {key} moved");
    }
}

#[test]
fn a_page_left_at_its_foot_returns_to_the_newest_thread() {
    let fake = Arc::new(Fake::console());
    let mut rt = eval(&fake, PHONE);
    leave(&mut rt);
    serve(&fake, 40);
    back_to_eval(&mut rt);
    fresh(&mut rt);
    assert_eq!(channel(&mut rt, |c| c.rows.len()), 40);
    let [_, y, _, h] = rect(&rt, "entry-40");
    assert!(y + h <= PHONE.1, "the newest is on screen");
}

#[test]
fn older_rows_that_no_longer_meet_the_newest_page_are_dropped_and_read_again() {
    let fake = Arc::new(Fake::console());
    let mut rt = eval(&fake, PHONE);
    scroll_up(&mut rt, PHONE);
    leave(&mut rt);
    serve(&fake, 80);
    back_to_eval(&mut rt);
    fresh(&mut rt);
    assert_eq!(
        channel(&mut rt, |c| (c.rows.len(), c.rows[0].id, c.next_before)),
        (30, 51, Some(51))
    );
    assert!(has(&rt, "entry-80"), "the reader's thread went: the foot");
}

#[test]
fn a_failed_refresh_keeps_the_rows_and_retries_and_a_left_page_is_not_read() {
    let fake = Arc::new(Fake::console());
    let mut rt = eval(&fake, PHONE);
    leave(&mut rt);
    let reads = asked(&fake, EVAL);
    rt.frame(10.1);
    rt.frame(10.1);
    assert_eq!(asked(&fake, EVAL), reads, "not on screen");
    fake.fail_reads(EVAL, Some(500));
    assert_eq!(back_to_eval(&mut rt), (true, 35));
    fresh(&mut rt);
    assert_eq!(channel(&mut rt, |c| c.rows.len()), 35);
    assert_eq!(asked(&fake, EVAL), reads + 1);
    rt.update(|st, _| {
        tick(st);
    });
    fresh(&mut rt);
    assert_eq!(asked(&fake, EVAL), reads + 2);
}

#[test]
fn a_change_of_address_and_an_ended_session_drop_the_kept_pages() {
    for ended in [false, true] {
        let fake = Arc::new(Fake::console());
        let mut rt = eval(&fake, PHONE);
        leave(&mut rt);
        rt.update(move |st, _| {
            assert!(st.pages.bytes() > 0);
            if ended {
                crate::ui::signin::refused(st, Box::new(|_, _| {}));
            } else {
                crate::ui::nav::reset(st, Screen::Stub(crate::ui::stub::Stub::new("Sign in")));
            }
            assert_eq!(st.pages.bytes(), 0, "ended {ended}");
        });
    }
}

#[test]
fn a_direct_page_returns_as_left_and_a_link_to_a_post_still_goes_to_it() {
    for size in [PHONE, WIDE] {
        let fake = Arc::new(Fake::console());
        direct::serve(&fake, &direct::fifty());
        let mut rt = direct::opened(&fake, size);
        scroll_up(&mut rt, size);
        let (key, y) = (91..=140)
            .map(|i| format!("message-{i}"))
            .find(|k| has(&rt, k) && rect(&rt, k)[1] > 200.0)
            .map(|k| {
                let y = rect(&rt, &k)[1];
                (k, y)
            })
            .expect("a message on screen");
        leave(&mut rt);
        tap(&mut rt, "role-coordinator");
        rt.frame(1.0 / 60.0);
        assert_eq!(
            channel(&mut rt, |c| (matches!(c.read, Read::Ready), c.messages.len())),
            (true, 50)
        );
        fresh(&mut rt);
        assert!((rect(&rt, &key)[1] - y).abs() < 1.0, "{size:?}: {key} moved");
        leave(&mut rt);
        tap(&mut rt, "role-coordinator");
        rt.update(|st, _| super::super::find(st).unwrap().goto = Some(140));
        fresh(&mut rt);
        let [_, y, _, h] = rect(&rt, "message-140");
        assert!(y >= 0.0 && y + h <= size.1, "{size:?}: the linked post");
    }
}
