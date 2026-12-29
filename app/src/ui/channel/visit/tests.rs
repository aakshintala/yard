use std::sync::Arc;

use rune::Runtime;

use super::super::direct::tests as direct;
use super::super::tests::{EVAL, channel, many, opened};
use super::super::{Read, Screen, State, tick, top_shown};
use crate::fixtures::Fake;
use crate::ui_tests::{MAC, PHONE, WIDE, has, read, rect, tap, until};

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
        rt.update(|st, _| st.due = Some(f64::INFINITY));
        assert_eq!(back_to_eval(&mut rt), (true, 35), "{size:?}");
        fresh(&mut rt);
        assert_eq!(asked(&fake, EVAL), reads + 1, "{size:?}: read at once");
        assert_eq!(
            channel(&mut rt, |c| (c.rows.len(), c.next_before)),
            (35, None)
        );
        assert!(
            (rect(&rt, &key)[1] - y).abs() < 1.0,
            "{size:?}: {key} moved"
        );
    }
}

#[test]
fn a_page_left_at_its_foot_returns_to_the_newest_thread() {
    let fake = Arc::new(Fake::console());
    let mut rt = eval(&fake, PHONE);
    leave(&mut rt);
    serve(&fake, 40);
    fake.serve(
        "/api/topics?work=eval&state=any&order=started&before=11",
        crate::fixtures::topics::page(&many(40), "work=eval&before=11"),
    );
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
    for before in [51, 21] {
        let query = format!("work=eval&before={before}");
        fake.serve(
            &format!("/api/topics?work=eval&state=any&order=started&before={before}"),
            crate::fixtures::topics::page(&many(80), &query),
        );
    }
    for rows in [60, 80] {
        rt.update(|st, _| top_shown(st));
        until(&mut rt, |st| {
            st.screens
                .iter()
                .any(|(_, s)| matches!(s, Screen::Channel(c) if c.rows.len() == rows))
        });
    }
    assert_eq!(ids(&mut rt), (1..=80).collect::<Vec<u64>>());
}

fn ids(rt: &mut Runtime<State>) -> Vec<u64> {
    channel(rt, |c| c.rows.iter().map(|r| r.id).collect())
}

/// `n` threads, each changed by `set`.
fn threads(n: i64, set: impl Fn(u64, &mut serde_json::Value)) -> String {
    let mut all: serde_json::Value = serde_json::from_str(&many(n)).unwrap();
    for t in all["topics"].as_array_mut().unwrap() {
        let id = t["id"].as_u64().unwrap();
        set(id, t);
    }
    all.to_string()
}

#[test]
fn a_return_reads_which_older_threads_were_read_elsewhere() {
    let fake = Arc::new(Fake::console());
    let mut rt = eval(&fake, PHONE);
    leave(&mut rt);
    // Only the oldest and the fourth stay unread.
    let now = threads(35, |id, t| t["unread"] = (id == 1 || id == 4).into());
    fake.serve(EVAL, crate::fixtures::topics::page(&now, "work=eval"));
    fake.serve(
        OLDER,
        crate::fixtures::topics::page(&now, "work=eval&before=6"),
    );
    back_to_eval(&mut rt);
    fresh(&mut rt);
    assert_eq!(channel(&mut rt, |c| c.unseen()), vec![1, 4]);
    assert_eq!(ids(&mut rt), (1..=35).collect::<Vec<u64>>());
}

#[test]
fn a_page_trimmed_to_fit_pages_back_with_no_gap() {
    let fake = Arc::new(Fake::console());
    // Five older threads of 4 MiB each, in a field that is not drawn: two must go.
    let big = threads(35, |id, t| {
        t["unread"] = false.into();
        if id <= 5 {
            t["state"] = "x".repeat(4 << 20).into();
        }
    });
    fake.serve(EVAL, crate::fixtures::topics::page(&big, "work=eval"));
    fake.serve(
        OLDER,
        crate::fixtures::topics::page(&big, "work=eval&before=6"),
    );
    let mut rt = opened(&fake, PHONE, "channel-eval");
    rt.update(|st, _| top_shown(st));
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.rows.len() == 35))
    });
    frames(&mut rt);
    leave(&mut rt);
    fake.serve(
        "/api/topics?work=eval&state=any&order=started&before=3",
        crate::fixtures::topics::page(&big, "work=eval&before=3"),
    );
    back_to_eval(&mut rt);
    fresh(&mut rt);
    assert_eq!(ids(&mut rt), (3..=35).collect::<Vec<u64>>());
    rt.update(|st, _| top_shown(st));
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.next_before.is_none()))
    });
    assert_eq!(ids(&mut rt), (1..=35).collect::<Vec<u64>>());
}

#[test]
fn a_page_open_while_the_session_ended_keeps_nothing_of_it() {
    let fake = Arc::new(Fake::console());
    let mut rt = eval(&fake, PHONE);
    let landed = read(&mut rt, |st| st.landed);
    rt.update(|st, _| {
        // A read is out as the session ends.
        tick(st);
        crate::ui::signin::refused(st, Box::new(|_, _| {}));
    });
    // The open page is emptied, and the read's late answer brings nothing back.
    until(&mut rt, move |st| st.landed > landed);
    assert_eq!(channel(&mut rt, |c| c.rows.len()), 0);
    rt.update(|st, _| crate::ui::signin::given(st));
    leave(&mut rt);
    fake.fail_reads(EVAL, Some(500));
    tap(&mut rt, "channel-eval");
    rt.frame(1.0 / 60.0);
    assert_eq!(channel(&mut rt, |c| c.rows.len()), 0);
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
    // The schedule is held, so a tick that falls due as the page returns adds no read.
    rt.update(|st, _| st.due = Some(f64::INFINITY));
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
fn a_page_left_while_older_pages_are_read_again_reads_no_more_of_them() {
    let fake = Arc::new(Fake::console());
    let all = threads(65, |id, t| t["unread"] = (id == 1).into());
    let middle = "/api/topics?work=eval&state=any&order=started&before=36";
    for (url, query) in [
        (EVAL, "work=eval"),
        (middle, "work=eval&before=36"),
        (OLDER, "work=eval&before=6"),
    ] {
        fake.serve(url, crate::fixtures::topics::page(&all, query));
    }
    let mut rt = opened(&fake, PHONE, "channel-eval");
    for rows in [60, 65] {
        rt.update(|st, _| top_shown(st));
        until(&mut rt, move |st| {
            st.screens
                .iter()
                .any(|(_, s)| matches!(s, Screen::Channel(c) if c.rows.len() == rows))
        });
    }
    leave(&mut rt);
    let older = asked(&fake, OLDER);
    fake.hold_reads(middle);
    back_to_eval(&mut rt);
    let held = Arc::clone(&fake);
    until(&mut rt, move |_| held.blocked() == 1);
    let landed = read(&mut rt, |st| st.landed);
    leave(&mut rt);
    fake.release_reads();
    until(&mut rt, move |st| st.landed > landed);
    assert_eq!(asked(&fake, OLDER), older);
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
            channel(&mut rt, |c| (
                matches!(c.read, Read::Ready),
                c.messages.len()
            )),
            (true, 50)
        );
        fresh(&mut rt);
        assert!(
            (rect(&rt, &key)[1] - y).abs() < 1.0,
            "{size:?}: {key} moved"
        );
        leave(&mut rt);
        tap(&mut rt, "role-coordinator");
        rt.update(|st, _| super::super::find(st).unwrap().goto = Some(140));
        fresh(&mut rt);
        let [_, y, _, h] = rect(&rt, "message-140");
        assert!(y >= 0.0 && y + h <= size.1, "{size:?}: the linked post");
    }
}

#[test]
fn a_trimmed_direct_conversation_is_whole_again_on_return() {
    let fake = Arc::new(Fake::console());
    direct::serve(&fake, &direct::fifty());
    // Five messages of 4 MiB each, in a field that is not drawn.
    let mut topic: serde_json::Value =
        serde_json::from_str(&direct::standing(&direct::fifty())).unwrap();
    for post in topic["posts"].as_array_mut().unwrap() {
        if post["id"]
            .as_u64()
            .is_some_and(|id| (91..=95).contains(&id))
        {
            post["repo"] = "x".repeat(4 << 20).into();
        }
    }
    fake.serve("/api/topics/90", topic.to_string());
    let mut rt = direct::opened(&fake, PHONE);
    let ids = |rt: &mut Runtime<State>| -> Vec<u64> {
        channel(rt, |c| c.messages.iter().map(|m| m.id).collect())
    };
    leave(&mut rt);
    fake.fail_reads("/api/direct/coordinator", Some(500));
    tap(&mut rt, "role-coordinator");
    fresh(&mut rt);
    assert!(ids(&mut rt).len() < 50, "the kept copy was trimmed");
    fake.fail_reads("/api/direct/coordinator", None);
    rt.update(|st, _| {
        tick(st);
    });
    fresh(&mut rt);
    assert_eq!(ids(&mut rt), (91..=140).collect::<Vec<u64>>());
}
